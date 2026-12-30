fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        winresource::WindowsResource::new().set_icon_with_id("assets/icon.ico", "1").compile().expect("아이콘 리소스를 만들지 못했다");
    }
}
