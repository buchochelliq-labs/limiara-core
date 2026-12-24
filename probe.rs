use std::os::unix::fs::MetadataExt;
fn main() {
    let path = std::env::temp_dir().join(format!("probe-{}", std::process::id()));
    std::fs::write(&path, b"x").unwrap();
    let real = std::fs::metadata(&path).unwrap();
    let show = |label: &str| {
        println!("-- {label}: real dev={} ino={}", real.dev(), real.ino());
        match std::fs::read_dir("/dev/fd") {
            Err(e) => println!("read_dir failed: {e}"),
            Ok(entries) => for entry in entries {
                let entry = match entry { Ok(e) => e, Err(e) => { println!("entry failed: {e}"); continue } };
                let p = entry.path();
                let stat = std::fs::metadata(&p).map(|m| (m.dev(), m.ino(), m.is_file()));
                let file = if stat.as_ref().map(|s| s.2).unwrap_or(false) { Some(std::fs::File::open(&p).and_then(|f| f.metadata()).map(|m| (m.dev(), m.ino()))) } else { None };
                println!("{} stat={stat:?} open+fstat={file:?}", p.display());
            },
        }
        for n in 0..32 {
            let p = format!("/dev/fd/{n}");
            if let Ok(m) = std::fs::metadata(&p) {
                let same = m.is_file().then(|| std::fs::File::open(&p).and_then(|f| f.metadata()).map(|m| m.dev() == real.dev() && m.ino() == real.ino()));
                println!("  by number {n}: stat same={} dev={} ino={} fstat same={same:?}", m.dev() == real.dev() && m.ino() == real.ino(), m.dev(), m.ino());
            }
        }
    };
    let held = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
    show("held");
    drop(held);
    show("closed");
    std::fs::remove_file(&path).unwrap();
}
