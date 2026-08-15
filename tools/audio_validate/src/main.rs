use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

const DEFAULT_SINK: &str = "alsa_output.usb-Yichip_USB-Audio_1723A_842-00.analog-stereo";
const DEFAULT_FP_CJS: &str = "fp.cjs";
const DEFAULT_ASSETS: &str = "assets";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut sink = DEFAULT_SINK.to_string();
    let mut play: Option<String> = None;
    let mut seconds = 10u64;
    let mut from = 4u64;
    let mut len = 6u64;
    let mut expect: Option<String> = None;
    let mut trials = 1u64;
    let mut fp_cjs = DEFAULT_FP_CJS.to_string();
    let mut assets = DEFAULT_ASSETS.to_string();
    let mut workdir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut want_sinks = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--sink" => { i += 1; sink = args[i].clone(); }
            "--play" => { i += 1; play = Some(args[i].clone()); }
            "--seconds" => { i += 1; seconds = args[i].parse().unwrap(); }
            "--from" => { i += 1; from = args[i].parse().unwrap(); }
            "--len" => { i += 1; len = args[i].parse().unwrap(); }
            "--expect" => { i += 1; expect = Some(args[i].clone()); }
            "--trials" => { i += 1; trials = args[i].parse().unwrap(); }
            "--fp-cjs" => { i += 1; fp_cjs = args[i].clone(); }
            "--assets" => { i += 1; assets = args[i].clone(); }
            "--workdir" => { i += 1; workdir = PathBuf::from(args[i].clone()); }
            "--list-sinks" => want_sinks = true,
            other => { eprintln!("unknown arg: {other}"); std::process::exit(2); }
        }
        i += 1;
    }

    if want_sinks {
        list_sinks();
        return;
    }

    let assets_dir = workdir.join(&assets);
    let bundle = assets_dir.join("sandbox.bundle.cjs");
    let fp_cjs_path = workdir.join(&fp_cjs);
    let out_dir = std::env::temp_dir().join("audio_validate");

    let mut hits = 0u64;
    for t in 0..trials {
        let raw = out_dir.join(format!("cap_{}.raw", t));
        std::fs::create_dir_all(&out_dir).unwrap();

        let played = play.clone();
        let rec = capture(&sink, &raw, seconds, played.as_deref());
        let fp = fingerprint(&fp_cjs_path, &bundle, &raw, from, len);
        if fp.is_empty() {
            eprintln!("[trial {t}] fingerprint empty");
            continue;
        }
        let res = match_audio(&fp, len);
        print_trial(t, &res, expect.as_deref());
        if let Some(exp) = &expect {
            if let Some(name) = &res.song_name {
                if name == exp {
                    hits += 1;
                }
            }
        }
        // clean up child if still alive
        if let Some(mut c) = rec {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    if trials > 1 {
        println!("HIT_RATE {}/{} = {:.1}%", hits, trials, hits as f64 * 100.0 / trials as f64);
    }
}

fn capture(sink: &str, raw: &std::path::Path, seconds: u64, play: Option<&str>) -> Option<Child> {
    let mut rec = Command::new("pw-record")
        .args(["--format", "f32", "--channels", "1", "--rate", "48000"])
        .arg(raw)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn pw-record");

    thread::sleep(Duration::from_millis(1000));

    // disconnect whatever currently feeds the record input, then link sink monitor
    let _ = Command::new("sh")
        .args(["-c", &format!(
            "for p in $(pw-link -i 2>/dev/null | rg 'pw-record:input_MONO' | awk '{{print $1}}'); do pw-link -d \"$p\" 2>/dev/null; done"
        )])
        .status();
    thread::sleep(Duration::from_millis(300));
    let _ = Command::new("pw-link")
        .args([format!("{sink}:monitor_FL"), "pw-record:input_MONO".to_string()])
        .status();

    if let Some(wav) = play {
        Command::new("pw-play")
            .args(["--volume", "1.0", wav])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok();
    }

    thread::sleep(Duration::from_secs(seconds));
    let _ = rec.kill();
    let _ = rec.wait();
    Some(rec)
}

fn fingerprint(fp_cjs: &PathBuf, bundle: &PathBuf, raw: &std::path::Path, from: u64, len: u64) -> String {
    let out = Command::new("node")
        .arg(fp_cjs)
        .arg(bundle)
        .arg(raw)
        .arg(from.to_string())
        .arg(len.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match out {
        Ok(c) => c,
        Err(e) => { eprintln!("node spawn err: {e}"); return String::new(); }
    };
    let mut buf = String::new();
    child.stdout.take().unwrap().read_to_string(&mut buf).unwrap();
    let _ = child.wait();
    let mut fp = String::new();
    let mut in_fp = false;
    for line in buf.lines() {
        if line == "FP_START" { in_fp = true; continue; }
        if line == "FP_END" { break; }
        if in_fp { fp.push_str(line); }
    }
    fp
}

struct MatchRes {
    song_name: Option<String>,
    song_id: Option<i64>,
    start_time: Option<i64>,
    code: i64,
    no_match: bool,
}

fn match_audio(fp: &str, len: u64) -> MatchRes {
    let url = "https://interface.music.163.com/api/music/audio/match";
    let mut res = MatchRes { song_name: None, song_id: None, start_time: None, code: 0, no_match: false };
    let body = ureq::post(url)
        .header("content-type", "application/x-www-form-urlencoded; charset=UTF-8")
        .header("origin", "chrome-extension://pgphbbekcgpfaekhcbjamjjkegcclhhd")
        .header("user-agent", "Mozilla/5.0")
        .send_form(vec![
            ("sessionId".to_string(), "441df692-afea-4a54-8aff-f5f20fd34f12".to_string()),
            ("algorithmCode".to_string(), "shazam_v2".to_string()),
            ("duration".to_string(), len.to_string()),
            ("rawdata".to_string(), fp.to_string()),
            ("times".to_string(), "2".to_string()),
            ("decrypt".to_string(), "1".to_string()),
        ]);
    match body {
        Ok(mut r) => {
            let text = r.body_mut().read_to_string().unwrap_or_default();
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                res.code = v["code"].as_i64().unwrap_or(0);
                let data = &v["data"];
                if data["noMatchReason"].as_i64().unwrap_or(0) != 0 {
                    res.no_match = true;
                }
                if let Some(first) = data["result"].as_array().and_then(|a| a.first()) {
                    res.song_id = first["song"]["id"].as_i64();
                    res.song_name = first["song"]["name"].as_str().map(|s| s.to_string());
                    res.start_time = first["startTime"].as_i64();
                }
            }
        }
        Err(e) => { eprintln!("match http err: {e}"); }
    }
    res
}

fn print_trial(t: u64, r: &MatchRes, expect: Option<&str>) {
    match &r.song_name {
        Some(name) => {
            let exp = expect.map(|e| if e == name { "OK" } else { "WRONG" }).unwrap_or("");
            println!("[trial {t}] HIT: {name} id={} startTime={} {}",
                r.song_id.map(|i| i.to_string()).unwrap_or_default(),
                r.start_time.map(|s| s.to_string()).unwrap_or_default(),
                exp);
        }
        None => {
            println!("[trial {t}] NO RESULT code={} noMatch={}", r.code, r.no_match);
        }
    }
}

fn list_sinks() {
    let out = Command::new("pw-dump").output();
    if let Ok(o) = out {
        if let Ok(text) = String::from_utf8(o.stdout) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(arr) = v.as_array() {
                    for p in arr {
                        let props = &p["info"]["props"];
                        if let Some(mc) = props["media.class"].as_str() {
                            if mc == "Audio/Sink" || mc == "Audio/Source" {
                                println!("{}  {}  state={}", mc, props["node.name"].as_str().unwrap_or(""), p["info"]["state"].as_str().unwrap_or(""));
                            }
                        }
                    }
                }
            }
        }
    }
}
