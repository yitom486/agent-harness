use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
};
use std::{sync::Mutex, time::Duration};
use turnforge_host::{
    CancellationToken, Command, Events, Interaction, Operation, Options, SharedAcp, interaction,
};

fn failed(error: impl std::fmt::Display) -> PyErr {
    PyRuntimeError::new_err(error.to_string())
}

#[pyclass(frozen)]
#[derive(Default)]
struct Cancellation(CancellationToken);

#[pymethods]
impl Cancellation {
    #[new]
    fn new() -> Self {
        Self::default()
    }
    fn cancel(&self) {
        self.0.cancel();
    }
}

#[pyclass(frozen)]
struct Live {
    live: Mutex<Option<Interaction>>,
    events: Events,
}

#[pymethods]
impl Live {
    #[new]
    fn new(timeout_ms: u32, automatic: bool) -> Self {
        let (live, events) = interaction(Duration::from_millis(timeout_ms.into()));
        Self {
            live: Mutex::new(Some(live.with_auto_approval(automatic))),
            events,
        }
    }
    fn next_event(&self, py: Python<'_>) -> Option<String> {
        py.detach(|| {
            self.events
                .recv_timeout(Duration::from_millis(30))
                .ok()
                .map(|v| v.to_string())
        })
    }
    fn respond(&self, id: &str, option: Option<String>) -> bool {
        self.events.respond(id, option)
    }
}
fn take(live: Option<&Live>) -> Option<Interaction> {
    live.and_then(|handle| handle.live.lock().unwrap().take())
}

#[pyfunction]
fn execute(
    py: Python<'_>,
    path: String,
    command: String,
    token: &Cancellation,
    live: Option<&Live>,
) -> PyResult<String> {
    py.detach(|| {
        let op: Command = serde_json::from_str(&command)
            .map_err(|_| PyValueError::new_err("invalid harness command or agent configuration"))?;
        op.execute(&path, &token.0, take(live)).map_err(failed)
    })
}

#[pyclass]
struct Bridge(Option<SharedAcp>);
#[pymethods]
impl Bridge {
    #[new]
    fn new(path: &str, options: &str) -> PyResult<Self> {
        let opts: Options = serde_json::from_str(options)
            .map_err(|_| PyValueError::new_err("invalid shared agent configuration"))?;
        Ok(Self(Some(opts.open(path).map_err(failed)?)))
    }
    fn execute(
        &self,
        py: Python<'_>,
        command: String,
        token: &Cancellation,
        live: Option<&Live>,
    ) -> PyResult<String> {
        let owner = self
            .0
            .as_ref()
            .ok_or_else(|| PyRuntimeError::new_err("shared bridge closed"))?;
        py.detach(|| {
            let op: Operation = serde_json::from_str(&command)
                .map_err(|_| PyValueError::new_err("invalid shared command"))?;
            op.run(owner, &token.0, take(live)).map_err(failed)
        })
    }
    fn close(&mut self, py: Python<'_>) {
        let owner = self.0.take();
        py.detach(move || drop(owner));
    }
}
#[pyfunction]
fn prepare_control(state: &str, command: &str) -> PyResult<String> {
    let parse =
        |s| serde_json::from_str(s).map_err(|_| PyValueError::new_err("invalid control input"));
    turnforge_host::session_controls::plan(&parse(state)?, parse(command)?)
        .map(|v| v.to_string())
        .map_err(PyValueError::new_err)
}

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(prepare_control, module)?)?;
    module.add_function(wrap_pyfunction!(execute, module)?)?;
    module.add_class::<Cancellation>()?;
    module.add_class::<Bridge>()?;
    module.add_class::<Live>()?;
    Ok(())
}
