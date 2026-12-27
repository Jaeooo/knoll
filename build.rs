fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new().set_icon_with_id("assets/icon.ico", "1").compile().expect("아이콘 리소스를 만들지 못했다");
}
