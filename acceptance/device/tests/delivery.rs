use std::{fs, process::Command};

fn device() -> String {
    fs::read_to_string("target/device")
        .unwrap()
        .trim()
        .to_owned()
}

// @spec: delivery/calculate
#[test]
fn calculate_and_read_back() {
    let name = device();
    assert!(matches!(name.as_str(), "apple" | "nvidia" | "amd"));
    let result = Command::new("target/program")
        .env("GITFAB_DEVICE", &name)
        .arg("--test")
        .output()
        .expect("build the requested GPU probe first");
    assert!(result.status.success());
    assert_eq!(result.stdout, format!("{name} 4096 verified\n").as_bytes());
}

// @spec: delivery/different
#[test]
fn no_cpu_or_device_fallback() {
    let other = if device() == "nvidia" {
        "amd"
    } else {
        "nvidia"
    };
    for name in ["cpu", other] {
        let status = Command::new("target/program")
            .env("GITFAB_DEVICE", name)
            .arg("--test")
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(2));
    }
}
