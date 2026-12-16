//! ratatui TUI 前端：终端可视化界面。
//!
//! 无参数启动时自动进入 crossterm raw mode + alternate screen。
//! 补丁操作通过 `std::thread::spawn` 异步执行，不阻塞界面响应。
//! Tokyo Night Dark 配色，Tab 式面板切换，丰富的视觉反馈。

mod app;
mod theme;
mod widgets;

use anyhow::Result;
use crossterm::{
    cursor::Show,
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};

use mipcmanager_patch::{i18n, ops};

use self::app::App;

/// 初始化或绘制出错时，同样要离开备用屏幕并恢复光标和键盘模式。
struct Screen;

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(std::io::stdout(), LeaveAlternateScreen, Show);
    }
}

pub fn run() -> Result<()> {
    // 先创建 App，退出时先恢复终端，再等待可能尚未结束的操作。
    let mut app = App::new(i18n::detect_lang(), ops::installation_status);
    enable_raw_mode()?;
    let _screen = Screen;
    let mut stdout = std::io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = ratatui::backend::CrosstermBackend::new(stdout);
    let mut terminal = ratatui::Terminal::new(backend)?;
    app.run_loop(&mut terminal)
}
