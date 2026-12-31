//! Runs a capability's operations with the providers a program or an example
//! binds. Each provider has one instance, whose state every caller shares.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::eval::{Env, Mode};
use super::{Host, Value};
use crate::syntax::{Function, ProviderBinding, operation_name};

/// A provider's operation, with the state its instance holds.
pub(crate) struct Provided<'a> {
    pub function: &'a Function,
    state: Option<&'a Mutex<Value>>,
}

impl Provided<'_> {
    fn lock(state: &Mutex<Value>) -> MutexGuard<'_, Value> {
        state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs the operation with `run` on `args`, a caller's. A stateful one
    /// also takes the instance's state, and its `Reply` holds the next. No
    /// operation reaches its own capability, so nothing else reads the state
    /// while it runs.
    pub fn answer(
        &self,
        mut args: Vec<(String, Value)>,
        run: impl FnOnce(&[(String, Value)]) -> Result<Value, String>,
    ) -> Result<Value, String> {
        let Some(state) = self.state else {
            return run(&args);
        };
        let now = Self::lock(state).clone();
        args.insert(0, (self.function.params[0].0.clone(), now));
        match run(&args)? {
            Value::Record(_, fields) => {
                let [(_, next), (_, value)] = <[_; 2]>::try_from(fields)
                    .map_err(|_| "a `Reply` holds a state and a value".to_string())?;
                *Self::lock(state) = next;
                Ok(value)
            }
            other => Err(format!("`{}` isn't a `Reply`", other.source())),
        }
    }
}

/// The providers bound for one run, over the runtime's functions, which an
/// example has none of.
pub(crate) struct Providers<'a> {
    host: Option<&'a dyn Host>,
    /// Each operation, by its name, with the function that runs it and the
    /// place of its provider's state.
    operations: HashMap<String, (&'a Function, Option<usize>)>,
    states: Vec<Mutex<Value>>,
}

impl<'a> Providers<'a> {
    /// The providers `bindings` name among `functions`, each stateful one at
    /// its first state.
    pub fn new(
        bindings: &[ProviderBinding],
        functions: &'a [Function],
        host: Option<&'a dyn Host>,
    ) -> Result<Self, String> {
        let mut operations = HashMap::new();
        let mut states = Vec::new();
        for binding in bindings {
            let state = match &binding.state {
                Some(first) => {
                    let first = Env::plain(&[], None, Mode::Code).eval(first)?;
                    states.push(Mutex::new(first));
                    Some(states.len() - 1)
                }
                None => None,
            };
            for function in functions {
                let provider = function
                    .operation
                    .as_ref()
                    .and_then(|o| o.provider.as_ref());
                if provider == Some(&binding.provider) {
                    let name = function.name.rsplit('.').next().unwrap_or_default();
                    let operation = operation_name(&binding.capability, name);
                    operations.insert(operation, (function, state));
                }
            }
        }
        Ok(Providers {
            host,
            operations,
            states,
        })
    }

    fn host(&self) -> Result<&'a dyn Host, String> {
        self.host
            .ok_or_else(|| "only `accord run` provides the runtime's functions".to_string())
    }
}

impl Host for Providers<'_> {
    fn call(&self, name: &str, args: &[(String, Value)]) -> Result<Value, String> {
        self.host()?.call(name, args)
    }

    fn chunk(&self, chunks: &Value) -> Result<Option<Vec<u8>>, String> {
        self.host()?.chunk(chunks)
    }

    fn item(&self, items: &Value) -> Result<Option<Vec<u8>>, String> {
        self.host()?.item(items)
    }

    fn mark(&self) -> usize {
        self.host.map_or(0, Host::mark)
    }

    fn release(&self, mark: usize) {
        if let Some(host) = self.host {
            host.release(mark);
        }
    }

    fn carries(&self, function: &str) -> bool {
        self.host.is_none_or(|host| host.carries(function))
    }

    fn provided(&self, operation: &str) -> Option<Provided<'_>> {
        let (function, state) = self.operations.get(operation)?;
        Some(Provided {
            function,
            state: state.map(|at| &self.states[at]),
        })
    }
}
