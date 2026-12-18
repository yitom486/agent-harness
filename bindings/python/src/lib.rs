use agent_harness_host::{CancellationToken, Command, Operation, Options, SharedAcp};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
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

#[pyfunction]
fn execute(
    py: Python<'_>,
    path: String,
    command: String,
    token: &Cancellation,
) -> PyResult<String> {
    py.detach(|| {
        let op: Command = serde_json::from_str(&command)
            .map_err(|_| PyValueError::new_err("invalid harness command or agent configuration"))?;
        op.execute(&path, &token.0).map_err(failed)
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
    fn execute(&self, py: Python<'_>, command: String, token: &Cancellation) -> PyResult<String> {
        let owner = self
            .0
            .as_ref()
            .ok_or_else(|| PyRuntimeError::new_err("shared bridge closed"))?;
        py.detach(|| {
            let op: Operation = serde_json::from_str(&command)
                .map_err(|_| PyValueError::new_err("invalid shared command"))?;
            op.run(owner, &token.0).map_err(failed)
        })
    }
    fn close(&mut self, py: Python<'_>) {
        let owner = self.0.take();
        py.detach(move || drop(owner));
    }
}
#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(execute, module)?)?;
    module.add_class::<Cancellation>()?;
    module.add_class::<Bridge>()?;
    Ok(())
}
