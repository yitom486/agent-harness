use crate::{Error, Image, ImageRef, MAX_IMAGES, Result};
use rusqlite::{Connection, params};

pub(super) fn manifest(images: &[Image]) -> Result<String> {
    serde_json::to_string(&images.iter().map(Image::info).collect::<Vec<_>>())
        .map_err(|_| Error::Invalid)
}

pub(super) fn save(db: &Connection, seq: i64, images: &[Image]) -> Result<()> {
    for (position, image) in images.iter().enumerate() {
        db.execute(
            "INSERT INTO turn_images(turn,position,data) VALUES(?,?,?)",
            params![seq, position as i64, image.bytes()],
        )?;
    }
    Ok(())
}

pub(super) fn load(db: &Connection, seq: i64, manifest: &str) -> Result<Vec<Image>> {
    let refs: Vec<ImageRef> = serde_json::from_str(manifest).map_err(|_| Error::DatabaseFormat)?;
    if refs.len() > MAX_IMAGES {
        return Err(Error::DatabaseFormat);
    }
    let mut stmt =
        db.prepare("SELECT position,data FROM turn_images WHERE turn=? ORDER BY position")?;
    let mut rows = stmt.query([seq])?;
    let mut images = Vec::new();
    for (position, info) in refs.iter().enumerate() {
        let row = rows.next()?.ok_or(Error::DatabaseFormat)?;
        let decode = if info.is_audio() {
            Image::audio
        } else {
            Image::new
        };
        let image = decode(&info.mime_type, row.get(1)?).map_err(|_| Error::DatabaseFormat)?;
        if row.get::<_, i64>(0)? != position as i64 || image.info() != info {
            return Err(Error::DatabaseFormat);
        }
        images.push(image);
    }
    if rows.next()?.is_some() {
        return Err(Error::DatabaseFormat);
    }
    crate::image::validate_images(&images)?;
    Ok(images)
}
