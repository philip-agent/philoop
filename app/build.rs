#[cfg(windows)]
#[path = "src/icon.rs"]
mod icon;

#[cfg(windows)]
fn main() {
    // Store the same mark in Explorer and in the native window.
    println!("cargo:rerun-if-changed=src/icon.rs");
    let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("philoop.ico");
    let n = icon::SIZE;
    let bytes = n * n * 4 + n * n / 8;
    let mut data = vec![0, 0, 1, 0, 1, 0, n as u8, n as u8, 0, 0, 1, 0, 32, 0];
    for value in [bytes + 40, 22, 40, n, n * 2, 0x200001, 0, bytes, 0, 0, 0, 0] {
        data.extend(value.to_le_bytes());
    }
    for row in icon::pixels(n).chunks(n as usize * 4).rev() {
        for px in row.chunks(4) {
            data.extend([px[2], px[1], px[0], px[3]]);
        }
    }
    data.resize(62 + bytes as usize, 0);
    std::fs::write(&path, data).unwrap();
    winresource::WindowsResource::new()
        .set_icon(path.to_str().unwrap())
        .set("FileDescription", "Philoop")
        .set("ProductName", "Philoop")
        .compile()
        .unwrap();
}

#[cfg(not(windows))]
fn main() {}
