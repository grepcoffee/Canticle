//! HID device enumeration for foot clickers/remotes, matching the real app's
//! `src/electron/utils/hid.ts` (`node-hid` -> `hidapi`, the direct Rust equivalent).

#[derive(Debug, Clone)]
pub struct HidDeviceInfo {
    pub vendor_id: u16,
    pub product_id: u16,
    pub product_string: Option<String>,
}

pub fn list_devices() -> anyhow::Result<Vec<HidDeviceInfo>> {
    let api = hidapi::HidApi::new()?;
    Ok(api
        .device_list()
        .map(|d| HidDeviceInfo {
            vendor_id: d.vendor_id(),
            product_id: d.product_id(),
            product_string: d.product_string().map(str::to_string),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real-world verification without requiring any attached hardware: enumerating
    /// HID devices on this machine must not error, whatever is or isn't plugged in.
    #[test]
    fn lists_real_hid_devices_without_erroring() {
        let devices = list_devices().expect("enumerate HID devices");
        println!("HID devices on this machine: {} found", devices.len());
        for d in devices.iter().take(5) {
            println!(
                "  {:04x}:{:04x} {:?}",
                d.vendor_id, d.product_id, d.product_string
            );
        }
    }
}
