// NCBL 加密工具 —— 移植自 netease-report-listen-song (桌面客户端 PLV/PLD 上报)
// 提供 ChaCha20 / RSA-256 Key Wrap / NCBL 加密 / PLV+PLD 构建 / 设备上下文提取

use rand::RngExt;
use serde_json::Value;

use crate::util::device::DeviceInfo;

const SIGMA: [u32; 4] = [0x61707865, 0x3320646e, 0x79622d32, 0x6b206574];

/// 网易 NCBL 专用 RSA-256 模数(已被因式分解,但 key wrap 只需公钥运算)
const RSA_N: &[u64] = &[0xfd90bd466ff9bc8a, 0x3fec2fbcf263b90d, 0x5c564879fa5d7aab, 0x89b31c1d5cb4139d];
const RSA_E: u64 = 65537;

const MAGIC: &[u8] = b"NCBL";
const NCBL_VERSION: u32 = 3;
const HEADER_FIXED_LEN: usize = 70;
const META_BLOCK_TYPE: u16 = 0x4343;
const DEFAULT_MAX_FRAME: usize = 0x8000;

/// 记录字段分隔符
pub const FIELD_SEP: char = '\x01';

// ---- RSA-256 Key Wrap ----
// N = 0xfd90bd466ff9bc8a3fec2fbcf263b90d5c564879fa5d7aab89b31c1d5cb4139d
fn rsa_n() -> num_bigint_dig::BigUint {
    let mut bytes = Vec::with_capacity(32);
    for w in RSA_N.iter() {
        bytes.extend_from_slice(&w.to_be_bytes());
    }
    num_bigint_dig::BigUint::from_bytes_be(&bytes)
}

/// keyB = keyA^e mod N (raw RSA, big-endian), 输出固定 32 字节
fn rsa_wrap(key_a: &[u8]) -> Vec<u8> {
    let n = rsa_n();
    let m = num_bigint_dig::BigUint::from_bytes_be(key_a);
    let e = num_bigint_dig::BigUint::from(RSA_E);
    let c = m.modpow(&e, &n);
    let bytes = c.to_bytes_be();
    let mut out = vec![0u8; 32];
    let len = bytes.len().min(32);
    out[32 - len..].copy_from_slice(&bytes[bytes.len() - len..]);
    out
}

#[inline]
fn rotl(x: u32, n: u32) -> u32 {
    (x << n) | (x >> (32 - n))
}

#[inline]
fn quarter_round(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = rotl(s[d], 16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = rotl(s[b], 12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = rotl(s[d], 8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = rotl(s[b], 7);
}

fn chacha_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12], out: &mut [u8; 64]) {
    let mut state = [0u32; 16];
    state[0] = SIGMA[0];
    state[1] = SIGMA[1];
    state[2] = SIGMA[2];
    state[3] = SIGMA[3];
    for i in 0..8 {
        state[4 + i] = u32::from_le_bytes([key[i * 4], key[i * 4 + 1], key[i * 4 + 2], key[i * 4 + 3]]);
    }
    state[12] = counter;
    state[13] = u32::from_le_bytes([nonce[0], nonce[1], nonce[2], nonce[3]]);
    state[14] = u32::from_le_bytes([nonce[4], nonce[5], nonce[6], nonce[7]]);
    state[15] = u32::from_le_bytes([nonce[8], nonce[9], nonce[10], nonce[11]]);

    let mut work = state;
    for _ in 0..10 {
        quarter_round(&mut work, 0, 4, 8, 12);
        quarter_round(&mut work, 1, 5, 9, 13);
        quarter_round(&mut work, 2, 6, 10, 14);
        quarter_round(&mut work, 3, 7, 11, 15);
        quarter_round(&mut work, 0, 5, 10, 15);
        quarter_round(&mut work, 1, 6, 11, 12);
        quarter_round(&mut work, 2, 7, 8, 13);
        quarter_round(&mut work, 3, 4, 9, 14);
    }

    for i in 0..16 {
        let v = work[i].wrapping_add(state[i]);
        out[i * 4] = v as u8;
        out[i * 4 + 1] = (v >> 8) as u8;
        out[i * 4 + 2] = (v >> 16) as u8;
        out[i * 4 + 3] = (v >> 24) as u8;
    }
}

/// ChaCha20: 以 counter 为起始块计数,一次性对整个数据施加密钥流
fn chacha20(key: &[u8], counter: u32, nonce: &[u8], data: &[u8]) -> Vec<u8> {
    let mut key_arr = [0u8; 32];
    key_arr.copy_from_slice(&key[..32]);
    let mut nonce_arr = [0u8; 12];
    nonce_arr.copy_from_slice(&nonce[..12]);
    let mut out = data.to_vec();
    let mut block = [0u8; 64];
    let mut off = 0usize;
    while off < out.len() {
        chacha_block(&key_arr, counter.wrapping_add((off / 64) as u32), &nonce_arr, &mut block);
        let end = (off + 64).min(out.len());
        for i in off..end {
            out[i] ^= block[i - off];
        }
        off = end;
    }
    out
}

/// 构造 NCBL 头部 (70 字节)
fn build_header(uuid: &[u8; 16], key_b: &[u8], header_len: usize, base_seq: u32, end_seq: u32, trailing_len: usize) -> Vec<u8> {
    let mut h = vec![0u8; HEADER_FIXED_LEN];
    h[0..4].copy_from_slice(MAGIC);
    h[4..8].copy_from_slice(&NCBL_VERSION.to_le_bytes());
    h[8..10].copy_from_slice(&(header_len as u16).to_le_bytes());
    h[10..26].copy_from_slice(uuid);
    h[26..58].copy_from_slice(key_b);
    h[58..62].copy_from_slice(&base_seq.to_le_bytes());
    h[62..66].copy_from_slice(&end_seq.to_le_bytes());
    h[66..70].copy_from_slice(&(trailing_len as u32).to_le_bytes());
    h
}

/// NCBL 加密: 输入 meta(JSON 字节)与 body(记录串字节),输出完整 NCBL 二进制
pub fn encrypt_ncbl(meta: &[u8], body: &[u8]) -> Vec<u8> {
    encrypt_ncbl_with(meta, body, None, None, None)
}

/// 可固定 keyA/uuid/baseSeq 的加密入口(测试用)
fn encrypt_ncbl_with(
    meta: &[u8],
    body: &[u8],
    key_a_fixed: Option<&[u8]>,
    uuid_fixed: Option<&[u8]>,
    base_seq_fixed: Option<u16>,
) -> Vec<u8> {
    let mut key_a = vec![0u8; 32];
    match key_a_fixed {
        Some(k) => key_a.copy_from_slice(&k[..32]),
        None => {
            let mut rng = rand::rng();
            for b in key_a.iter_mut() {
                *b = rng.random();
            }
        }
    }
    if key_a[0] >= 0xa3 {
        key_a[0] = 0xa2;
    }
    let key_b = rsa_wrap(&key_a);

    // uuid v4
    let mut uuid = vec![0u8; 16];
    match uuid_fixed {
        Some(u) => uuid.copy_from_slice(&u[..16]),
        None => {
            let mut rng = rand::rng();
            for b in uuid.iter_mut() {
                *b = rng.random();
            }
            uuid[6] = (uuid[6] & 0x0f) | 0x40;
            uuid[8] = (uuid[8] & 0x3f) | 0x80;
        }
    }
    let uuid: [u8; 16] = uuid.try_into().unwrap();

    let nonce = &uuid[..12];
    let counter = u32::from_le_bytes([uuid[12], uuid[13], uuid[14], uuid[15]]) >> 2;
    let base_seq = match base_seq_fixed {
        Some(b) => b as u32,
        None => rand::rng().random::<u16>() as u32,
    };

    // meta block (0x4343), 用 keyB 加密
    let meta_cipher = chacha20(&key_b, counter, nonce, meta);
    let mut meta_block = Vec::with_capacity(4 + meta_cipher.len());
    meta_block.extend_from_slice(&META_BLOCK_TYPE.to_le_bytes());
    meta_block.extend_from_slice(&(meta_cipher.len() as u16).to_le_bytes());
    meta_block.extend_from_slice(&meta_cipher);
    let header_len = HEADER_FIXED_LEN + meta_block.len();

    // body 用 zstd 压缩后分帧, 每帧用 keyA 加密
    let compressed = match zstd::bulk::compress(body, 0) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[ncbl] zstd compress failed: {e}");
            return Vec::new();
        }
    };

    let mut trailing = Vec::new();
    let mut seq = base_seq;
    let mut off = 0usize;
    loop {
        let end = (off + DEFAULT_MAX_FRAME).min(compressed.len());
        let slice = &compressed[off..end];
        let cipher = chacha20(&key_a, counter, nonce, slice);
        trailing.extend_from_slice(&(cipher.len() as u16).to_le_bytes());
        trailing.extend_from_slice(&seq.to_le_bytes());
        trailing.extend_from_slice(&cipher);
        seq += 1;
        if end >= compressed.len() {
            break;
        }
        off = end;
    }
    let frame_count = seq - base_seq;

    let header = build_header(&uuid, &key_b, header_len, base_seq, base_seq + frame_count - 1, trailing.len());

    let mut out = Vec::with_capacity(header.len() + meta_block.len() + trailing.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&meta_block);
    out.extend_from_slice(&trailing);
    out
}

/// 单条记录: <time>\x01<action>\x01<json>
pub fn build_record(time: u64, action: &str, data: &str) -> String {
    format!("{}{}{}{}{}", time, FIELD_SEP, action, FIELD_SEP, data)
}

/// 多条记录拼接(无额外分隔符)
pub fn build_records(records: &[(u64, &str, String)]) -> String {
    records.iter().map(|(t, a, d)| build_record(*t, a, d)).collect()
}

// ---- 上下文 ----
#[derive(Clone)]
pub struct NcblApp {
    pub nsm: String,
    pub cid: String,
    pub channel: String,
    pub version: String,
    pub version_code: String,
    pub build_code: String,
}

#[derive(Clone)]
pub struct NcblDevice {
    pub id: String,
    pub ti: String,
    pub sign: String,
    pub model: String,
    pub nnid: String,
    pub nuid: String,
    pub csrf: String,
    pub system_type: String,
    pub system_version: String,
}

#[derive(Clone)]
pub struct NcblAuth {
    pub id: String,
    pub token: String,
    pub session_id: String,
    pub vip_type: String,
}

#[derive(Clone)]
pub struct NcblCtx {
    pub app: NcblApp,
    pub device: NcblDevice,
    pub auth: NcblAuth,
}

/// 从 cookie 字符串提取设备/认证上下文,缺省回退到桌面客户端默认值
pub fn extract_context(cookie: &str) -> NcblCtx {
    extract_context_with(cookie, None)
}

/// 从 cookie 提取上下文,并用持久设备身份覆盖 deviceId/NMTID/model/nnid/nuid/clientSign
pub fn extract_context_with(cookie: &str, device: Option<&DeviceInfo>) -> NcblCtx {
    let mut ctx = extract_context_inner(cookie);
    if let Some(dev) = device {
        if !dev.device_id.is_empty() {
            ctx.device.id = dev.device_id.clone();
        }
        if !dev.nmtid.is_empty() {
            ctx.device.ti = dev.nmtid.clone();
        }
        if !dev.model.is_empty() {
            ctx.device.model = dev.model.clone();
        }
        if !dev.nnid.is_empty() {
            ctx.device.nnid = dev.nnid.clone();
        }
        if !dev.nuid.is_empty() {
            ctx.device.nuid = dev.nuid.clone();
        }
        if !dev.client_sign.is_empty() {
            ctx.device.sign = dev.client_sign.clone();
        }
    }
    ctx
}

fn extract_context_inner(cookie: &str) -> NcblCtx {
    let mut os = "pc".to_string();
    let mut osver = "Microsoft-Windows-10-Professional-build-19045-64bit".to_string();
    let mut appver = "3.1.35".to_string();
    let mut versioncode = "205293".to_string();
    let mut channel = "netease".to_string();
    let mut buildver = String::new();
    let mut device_id = String::new();
    let mut s_device_id = String::new();
    let mut nmtid = String::new();
    let mut client_sign = String::new();
    let mut model = String::new();
    let mut mobilename = String::new();
    let mut nnid = ",".to_string();
    let mut nuid = String::new();
    let mut csrf = String::new();
    let mut nsm = "1.0.0".to_string();
    let mut wncmid = String::new();
    let mut music_u = String::new();
    let mut session_id = String::new();
    let mut vip_type = String::new();

    for part in cookie.split(';') {
        let part = part.trim();
        let Some(idx) = part.find('=') else { continue };
        let (k, v) = (&part[..idx], &part[idx + 1..]);
        match k {
            "os" => os = v.to_string(),
            "osver" => osver = v.to_string(),
            "appver" => appver = v.to_string(),
            "versioncode" => versioncode = v.to_string(),
            "channel" => channel = v.to_string(),
            "buildver" => buildver = v.to_string(),
            "deviceId" => device_id = v.to_string(),
            "sDeviceId" => s_device_id = v.to_string(),
            "NMTID" => nmtid = v.to_string(),
            "clientSign" => client_sign = v.to_string(),
            "mode" => model = v.to_string(),
            "mobilename" => mobilename = v.to_string(),
            "_ntes_nnid" => nnid = v.to_string(),
            "_ntes_nuid" => nuid = v.to_string(),
            "__csrf" => csrf = v.to_string(),
            "WEVNSM" => nsm = v.to_string(),
            "WNMCID" => wncmid = v.to_string(),
            "MUSIC_U" => music_u = v.to_string(),
            "JSESSIONID-WYYY" => session_id = v.to_string(),
            "vipType" => vip_type = v.to_string(),
            _ => {}
        }
    }

    let cid = if wncmid.is_empty() {
        // 生成 WNMCID
        let chars = b"abcdefghijklmnopqrstuvwxyz";
        let mut rng = rand::rng();
        let rnd: String = (0..6).map(|_| chars[rng.random_range(0..26)] as char).collect();
        let ts = chrono::Utc::now().timestamp_millis();
        format!("{}.{}.01.0", rnd, ts)
    } else {
        wncmid
    };

    NcblCtx {
        app: NcblApp {
            nsm,
            cid,
            channel,
            version: appver,
            version_code: versioncode,
            build_code: buildver,
        },
        device: NcblDevice {
            id: if device_id.is_empty() { s_device_id } else { device_id },
            ti: nmtid,
            sign: client_sign,
            model: if model.is_empty() { mobilename } else { model },
            nnid,
            nuid,
            csrf,
            system_type: os,
            system_version: osver,
        },
        auth: NcblAuth {
            id: String::new(),
            token: music_u,
            session_id,
            vip_type,
        },
    }
}

/// 构建上传用的 Cookie 串
pub fn build_cookie_str(ctx: &NcblCtx) -> String {
    let mut parts = Vec::new();
    parts.push(format!("JSESSIONID-WYYY={}", ctx.auth.session_id));
    parts.push(format!("MUSIC_U={}", ctx.auth.token));
    parts.push(format!("NMTID={}", ctx.device.ti));
    parts.push(format!("WEVNSM={}", ctx.app.nsm));
    parts.push(format!("WNMCID={}", ctx.app.cid));
    parts.push(format!("__csrf={}", ctx.device.csrf));
    parts.push("__remember_me=true".to_string());
    parts.push("_iuqxldmzr_=33".to_string());
    parts.push(format!("_ntes_nnid={}", ctx.device.nnid));
    parts.push(format!("_ntes_nuid={}", ctx.device.nuid));
    parts.push(format!("appver={}.{}", ctx.app.version, ctx.app.version_code));
    parts.push(format!("channel={}", ctx.app.channel));
    parts.push(format!("clientSign={}", ctx.device.sign));
    parts.push(format!("deviceId={}", ctx.device.id));
    parts.push(format!("mode={}", ctx.device.model));
    parts.push("ntes_kaola_ad=1".to_string());
    parts.push(format!("os={}", ctx.device.system_type));
    parts.push(format!("osver={}", ctx.device.system_version));
    parts.join("; ")
}

/// 构建 NCBL meta JSON (设备/认证元数据)
pub fn build_meta_json(ctx: &NcblCtx) -> Vec<u8> {
    let mut m = serde_json::Map::new();
    m.insert("JSESSIONID-WYYY".into(), Value::String(ctx.auth.session_id.clone()));
    m.insert("MUSIC_U".into(), Value::String(ctx.auth.token.clone()));
    m.insert("NMTID".into(), Value::String(ctx.device.ti.clone()));
    m.insert("WEVNSM".into(), Value::String(ctx.app.nsm.clone()));
    m.insert("WNMCID".into(), Value::String(ctx.app.cid.clone()));
    m.insert("__csrf".into(), Value::String(ctx.device.csrf.clone()));
    m.insert("_iuqxldmzr_".into(), Value::String("33".into()));
    m.insert("_ntes_nnid".into(), Value::String(ctx.device.nnid.clone()));
    m.insert("_ntes_nuid".into(), Value::String(ctx.device.nuid.clone()));
    m.insert("appver".into(), Value::String(format!("{}.{}", ctx.app.version, ctx.app.version_code)));
    m.insert("channel".into(), Value::String(ctx.app.channel.clone()));
    m.insert("clientSign".into(), Value::String(ctx.device.sign.clone()));
    m.insert("deviceId".into(), Value::String(ctx.device.id.clone()));
    m.insert("mode".into(), Value::String(ctx.device.model.clone()));
    m.insert("ntes_kaola_ad".into(), Value::String("1".into()));
    m.insert("os".into(), Value::String(ctx.device.system_type.clone()));
    m.insert("osver".into(), Value::String(ctx.device.system_version.clone()));
    serde_json::to_vec(&Value::Object(m)).unwrap_or_default()
}

/// 歌曲/来源信息 (PLV/PLD 输入)
#[derive(Clone)]
pub struct NcblSong {
    pub id: String,
    pub bitrate: u32,
    pub level: String,
    pub time: u64,      // 总时长(秒)
    pub vip_type: String,
}

#[derive(Clone)]
pub struct NcblSource {
    pub id: String,
    pub ty: String,
    pub name: String,
}

/// 构建 PLV 记录 JSON (播放开始)
pub fn build_plv(ctx: &NcblCtx, song: &NcblSong, source: &NcblSource) -> String {
    let now = chrono::Utc::now().timestamp_millis();
    let add_refer = format!(
        "[F:63][{}#933#{}#{}#c9156c3][e][2][23][cell_pc_songlist_song:2|page_pc_songlist_songflow|page_mine_like_music][{}:song:x:x|:::|{}:list::]",
        now, ctx.app.version, ctx.app.version_code, song.id, source.id
    );
    let multi_refers = serde_json::json!([
        "[F:26][s][18][_ai]",
        "[F:26][s][12][_ai]",
        format!("[F:63][{}#933#{}#{}#c9156c3][e][2][8][cell_pc_main_tab_entrance:6|page_pc_main_tab][我喜欢的音乐:spm::|:::]", now, ctx.app.version, ctx.app.version_code),
        "[F:26][s][5][_ai]",
        "[F:26][s][0][_ai]",
    ]);
    let obj = serde_json::json!({
        "mode": "circulation",
        "download": 0,
        "alg": "",
        "status": "front",
        "id": song.id,
        "bitrate": song.bitrate,
        "type": "song",
        "is_listentogether": 0,
        "source": source.name,
        "is_heart": 0,
        "resource_ratio": "",
        "resource_time": song.time,
        "musiceffect_id": "",
        "app_mode": 2,
        "bitrate_level": song.level,
        "_addrefer": add_refer,
        "_multirefers": multi_refers,
        "vipType": song.vip_type,
        "fee": 1,
        "file": 4,
        "rightSource": 0,
        "sourceId": source.id,
        "sourcetype": source.ty,
        "libra_abt": "",
        "channel": ctx.app.channel,
        "curStartChannel": "",
    });
    serde_json::to_string(&obj).unwrap_or_default()
}

/// 构建 PLD 记录 JSON (播放结束)
pub fn build_pld(ctx: &NcblCtx, song: &NcblSong, source: &NcblSource, played: u64) -> String {
    let now = chrono::Utc::now().timestamp_millis();
    let add_refer = format!(
        "[F:63][{}#616#{}#{}#c9156c3][e][2][92][btn_pc_cover_play|cell_pc_songlist_song:6|page_pc_songlist_songflow|page_mine_like_music][:::|{}:song:x:x|:::|{}:list::]",
        now, ctx.app.version, ctx.app.version_code, song.id, source.id
    );
    let multi_refers = serde_json::json!([
        "[F:26][s][87][_ai]",
        "[F:26][s][81][_ai]",
        "[F:26][s][75][_ai]",
        "[F:26][s][69][_ai]",
        "[F:26][s][63][_ai]",
    ]);
    let obj = serde_json::json!({
        "mode": "circulation",
        "download": 0,
        "alg": "",
        "status": "front",
        "id": song.id,
        "time": played,
        "type": "song",
        "is_listentogether": 0,
        "source": source.name,
        "is_heart": 0,
        "realtime": played,
        "resource_ratio": "",
        "resource_time": song.time,
        "musiceffect_id": "1001",
        "app_mode": 1,
        "lyriceffect": "default",
        "displayMode": "classic",
        "bitrate": song.bitrate,
        "bitrate_level": song.level,
        "_addrefer": add_refer,
        "_multirefers": multi_refers,
        "vipType": song.vip_type,
        "fee": 8,
        "file": 4,
        "rightSource": 0,
        "sourceId": source.id,
        "sourcetype": source.ty,
        "end": "interrupt",
        "libra_abt": "",
        "channel": ctx.app.channel,
        "curStartChannel": "",
    });
    serde_json::to_string(&obj).unwrap_or_default()
}

/// 生成上传文件名: op_{5位}_{seq}_{10位}
pub fn build_file_name(seq: u32) -> String {
    let a = rand::rng().random_range(10000..100000);
    let rand = rand::rng().random_range(1..u32::MAX);
    format!("op_{}_{}_{}", a, seq, rand)
}

pub fn random_hex(len: usize) -> String {
    let mut rng = rand::rng();
    let data: Vec<u8> = (0..len).map(|_| rng.random()).collect();
    hex::encode(&data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_matches_node_reference() {
        // 与 api-enhanced util/ncbl.js encryptNCBL 固定参数输出对比
        let key_a = hex::decode("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f").unwrap();
        let uuid = hex::decode("000102030405060708090a0b0c0d0e0f").unwrap();
        let meta = br#"{"MUSIC_U":"abc","NMTID":"def"}"#;
        let body = b"1730000000\x01_plv\x01{\"id\":\"1\"}";
        let out = encrypt_ncbl_with(meta, body, Some(&key_a), Some(&uuid), Some(0x0102));
        let expected = "4e43424c030000006900000102030405060708090a0b0c0d0e0fdda20437ce173c34273cb03bffb85db8f3ce53bc2f1334a752303d26890094af02010000020100002900000043431f0002c7b9a58eae6028594bef7d413e54377fba1bcd0c68f76ca3fb5a8fc53f4823000201000020e01d0ee904a475222113ebbc372b037e10a33d78b9f1904fbf7ab3613e476094bd05";
        assert_eq!(hex::encode(&out), expected);
    }
}
