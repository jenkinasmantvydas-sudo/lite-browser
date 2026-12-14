// Runs before the program is compiled. On Windows it embeds the logo into
// lite-browser.exe (so Explorer, the taskbar and the installer show it).
// If anything goes wrong, the build still succeeds, just without the icon.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico");
        resource.set("ProductName", "Lite Browser");
        resource.set("LegalCopyright", "Copyright (c) 2026 jenkinasmantvydas-sudo. MIT licence.");
        resource.set("CompanyName", "jenkinasmantvydas-sudo");
        resource.set("FileDescription", "Lite Browser");
        resource.set("OriginalFilename", "lite-browser.exe");
        if let Err(error) = resource.compile() {
            println!("cargo:warning=could not embed the icon: {error}");
        }
    }
}
