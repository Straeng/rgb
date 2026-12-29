//! The registered hardware platforms and what each one found.

use rgb_core::{Backend, Device, Host, log};

/// Register new hardware platforms here.
fn backends() -> Vec<Box<dyn Backend>> {
    vec![
        Box::new(rgb_asus::AsusBackend),
        Box::new(rgb_msi::MsiBackend),
    ]
}

pub struct Module {
    pub name: &'static str,
    pub devices: Vec<Box<dyn Device>>,
    pub error: Option<String>,
}

/// One failing platform does not stop the others from working.
pub fn discover(host: &Host) -> Vec<Module> {
    backends()
        .iter()
        .map(|b| {
            let (devices, error) = match b.discover(host) {
                Ok(devices) => (devices, None),
                Err(e) => (Vec::new(), Some(e.to_string())),
            };
            log::line(format_args!(
                "{}: {} device(s){}",
                b.name(),
                devices.len(),
                error.as_deref().map_or(String::new(), |e| format!(", {e}"))
            ));
            Module {
                name: b.name(),
                devices,
                error,
            }
        })
        .collect()
}
