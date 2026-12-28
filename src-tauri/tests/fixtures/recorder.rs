//! Controlled FFmpeg substitute. Never opens a device or a window.
use std::{env, fs, io::Write, path::Path, process, thread, time::Duration};

fn main() {
    let exe = env::current_exe().unwrap();
    let dir = exe.parent().unwrap();
    let case = fs::read_to_string(dir.join("case")).unwrap();
    let args: Vec<_> = env::args().skip(1).collect();
    let value = |key| {
        args.windows(2)
            .find(|pair| pair[0] == key)
            .map(|pair| pair[1].as_str())
    };
    let has = |key| args.iter().any(|arg| arg == key);
    if has("-encoders") {
        println!(" V..... h264_nvenc\n V..... h264_qsv\n V..... h264_amf\n V..... libx264");
        return;
    }
    let mut trace = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join("trace"))
        .unwrap();
    let encoder = value("-c:v").unwrap_or("decode");
    let input = value("-i").unwrap_or("");
    let output = Path::new(args.last().unwrap());
    let source = if input.starts_with("testsrc2") {
        "generated"
    } else if input.starts_with("gfxcapture=hwnd=") {
        "window"
    } else if has("framecrc") {
        "decode"
    } else {
        "unexpected"
    };
    writeln!(trace, "{source} {encoder} {}", process::id()).unwrap();
    if args
        .iter()
        .any(|arg| arg.contains("ddagrab") || arg.contains("tcp://"))
    {
        panic!("scope widened");
    }
    if source == "decode" {
        if case == "empty" {
            return;
        }
        if has("showinfo") {
            eprintln!("yuv420p(tv, bt470bg/bt709/iec61966-2-1, progressive) fmt:yuv420p mean:[98 97 89] color_range:tv color_space:bt470bg color_primaries:bt709 color_trc:iec61966-2-1");
        }
        println!("#dimensions 0: 640x360\n#tb 0: 1/60");
        for n in 0..12 {
            println!("0, {n}, {n}, 1, 345600, 0x00000000");
        }
        return;
    }
    if source == "generated" {
        if case == "hang" || (case == "retry" && encoder == "h264_qsv") {
            thread::sleep(Duration::from_secs(60));
        }
        if (case == "busy" || case == "retry") && encoder != "libx264" {
            eprintln!("Error while opening encoder");
            process::exit(1);
        }
        fs::write(output, b"nonempty but not video").unwrap();
        return;
    }
    assert_eq!(source, "window");
    assert!(input.contains("width=640:height=360"));
    assert!(!output.exists());
    if case == "busy"
        || (case == "device" && input.contains("hwdownload"))
        || (case == "livebusy" && encoder == "h264_qsv")
    {
        fs::write(
            output,
            b"\x00\x00\x00\x10ftypisom\x00\x00\x00\x00\x00\x00\x00\x08moov\x00\x00\x00\x09mdat\x01",
        )
        .unwrap();
        println!("source=5\nframe=6");
        std::io::stdout().flush().unwrap();
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        return;
    }
    fs::write(output, b"retained attempt").unwrap();
    match case.as_str() {
        "width" => eprintln!("gfxcapture: Width 640 exceeds 512. Error while opening encoder. Function not implemented"),
        "disk" => eprintln!("gfxcapture: Error while opening encoder. No space left on device"),
        "device" => eprintln!("D3D11 device removed"),
        "livebusy" => eprintln!("OpenEncodeSessionEx failed"),
        "audio" => eprintln!("[aost#0:1/aac] Error while opening encoder"),
        "access" => eprintln!("gfxcapture: Access denied. Error while opening encoder"),
        _ => eprintln!("gfxcapture: Function not implemented"),
    }
    process::exit(if case == "generic" { 216 } else { -40 });
}
