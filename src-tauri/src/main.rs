#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "linux")]
    if let Some(code) = hinglish_voice_agent_lib::cli::try_run_cli() {
        std::process::exit(code);
    }
    hinglish_voice_agent_lib::run();
}
