// 静听（LocalMusicPlayer）——二进制入口。
//
// release 构建下隐藏控制台窗口；调试构建保留控制台便于看日志。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    local_music_player_lib::run();
}
