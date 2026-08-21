pub mod about;
pub mod assets;
pub mod config;
pub mod metadata;
pub mod playback_session;
pub mod playlist;
pub mod remote_fetch;
pub mod session;
pub mod spectrogram;
pub mod theme_loader;

/// 生成一套持久设备身份(首次运行/缺失时调用)
pub fn device_identity() -> ncm_api::util::device::DeviceInfo {
    ncm_api::util::device::DeviceInfo::generate()
}
