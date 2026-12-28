//! The registered hardware platforms and what each one found.

use rgb_core::{Backend, Device};

/// Register new hardware platforms here.
fn backends() -> Vec<Box<dyn Backend>> {
    vec![Box::new(rgb_msi::MsiBackend)]
}

pub struct Module {
    pub name: &'static str,
    pub devices: Vec<Box<dyn Device>>,
    pub error: Option<String>,
}

/// One failing platform does not stop the others from working.
pub fn discover() -> Vec<Module> {
    backends()
        .iter()
        .map(|b| {
            let (devices, error) = match b.discover() {
                Ok(devices) => (devices, None),
                Err(e) => (Vec::new(), Some(e.to_string())),
            };
            Module {
                name: b.name(),
                devices,
                error,
            }
        })
        .collect()
}
