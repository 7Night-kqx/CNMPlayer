/// 设备 ID 生成
use rand::RngExt;

/// 生成 52 位十六进制设备 ID
pub fn generate_device_id() -> String {
    let hex_chars = b"0123456789ABCDEF";
    let mut rng = rand::rng();
    (0..52)
        .map(|_| hex_chars[rng.random_range(0..16)] as char)
        .collect()
}

/// 生成随机 hex 字符串（指定字节数，输出 hex）
pub fn random_hex(bytes: usize) -> String {
    let mut rng = rand::rng();
    let data: Vec<u8> = (0..bytes).map(|_| rng.random()).collect();
    hex::encode(&data)
}

/// 生成 WNMCID
pub fn generate_wnmcid() -> String {
    let mut rng = rand::rng();
    let chars = b"abcdefghijklmnopqrstuvwxyz";
    let random_str: String = (0..6)
        .map(|_| chars[rng.random_range(0..26)] as char)
        .collect();
    let timestamp = chrono::Utc::now().timestamp_millis();
    format!("{}.{}.01.0", random_str, timestamp)
}

/// 设备身份信息 —— 持久化,登录与上报统一使用
///
/// 此前 deviceId 为每进程随机、NMTID 每次请求随机、NCBL 上报甚至为空,
/// 导致后端无法把上报归到某台已知设备(听歌记录显示「未知设备」)。
/// 现在生成一套稳定的设备身份,登录与 NCBL 上报共用同一 deviceId/model。
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub device_id: String,
    pub nmtid: String,
    pub model: String,
    pub nnid: String,
    pub nuid: String,
    pub client_sign: String,
}

impl DeviceInfo {
    /// 生成一套新的持久设备身份(首次运行/缺失时调用)
    pub fn generate() -> Self {
        let nuid = random_hex(16);
        let now_ms = chrono::Utc::now().timestamp_millis();
        Self {
            device_id: generate_device_id(),
            nmtid: random_hex(16),
            model: "MS-7C02".to_string(),
            nnid: format!("{},{}", nuid, now_ms),
            nuid,
            client_sign: random_hex(16),
        }
    }
}
