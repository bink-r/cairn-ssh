//! Puts the icon and the version into the program for Windows, which shows them in
//! Explorer, the taskbar, and the properties of the file.

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        const ICON: &str = "../../assets/logo/icon.ico";
        println!("cargo:rerun-if-changed={ICON}");
        // The version comes from Cargo.toml.
        winresource::WindowsResource::new()
            .set_icon(ICON)
            .set("ProductName", "Cairn")
            // The task manager shows this as the name.
            .set("FileDescription", "Cairn")
            .set("OriginalFilename", "cairn.exe")
            .compile()?;
    }
    Ok(())
}
