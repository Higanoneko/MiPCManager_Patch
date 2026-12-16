//! 命令行程序无参数启动时进入的终端菜单。
//!
//! 后台线程执行耗时操作。终端读写出错时先恢复屏幕和键盘模式，再等待任务结束。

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
