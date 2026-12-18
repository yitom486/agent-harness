-- The ordered manifest is part of request identity. Bytes never appear in history.
ALTER TABLE turns ADD COLUMN images TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(images));
CREATE TABLE turn_images (
    turn INTEGER NOT NULL REFERENCES turns(seq) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK(position BETWEEN 0 AND 7),
    data BLOB NOT NULL CHECK(length(data) BETWEEN 1 AND 8388608),
    PRIMARY KEY(turn,position)
) STRICT, WITHOUT ROWID;
PRAGMA user_version = 8;
