//! TUI 可复用渲染构件。

use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, Paragraph, Tabs},
};

use super::theme;
use mipcplus::i18n::{self, Lang};
use unicode_segmentation::UnicodeSegmentation;

pub fn draw_tabs(f: &mut Frame, area: Rect, titles: &[&str], active: usize) {
    let items: Vec<Line> = titles
        .iter()
        .enumerate()
        .map(|(i, t)| {
            Line::from(Span::styled(
                format!("  {t}  "),
                theme::tab_active(i == active),
            ))
        })
        .collect();
    f.render_widget(
        Tabs::new(items)
            .block(Block::default().style(Style::default().bg(theme::SURFACE)))
            .divider(Span::from(" "))
            .highlight_style(theme::tab_active(true)),
        area,
    );
}

pub fn draw_content_block<'a>(title: &'a str, focused: bool) -> Block<'a> {
    let style = if focused {
        theme::border_focused()
    } else {
        theme::border_default()
    };
    Block::default()
        .borders(Borders::ALL)
        .border_style(style)
        .title(format!(" {title} "))
        .title_style(if focused {
            Style::default()
                .fg(theme::ACCENT)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::DIM)
        })
        .style(Style::default().bg(theme::BG))
}

#[allow(clippy::too_many_arguments)]
pub fn draw_patch_row(
    area: Rect,
    f: &mut Frame,
    name: &str,
    desc: &str,
    is_selected: bool,
    buttons: &[(bool, &str)],
    hovered_btn: usize,
    extra: Option<&[Line]>,
) {
    let bg_style = if is_selected {
        Style::default().bg(theme::SURFACE)
    } else {
        Style::default()
    };
    f.render_widget(Block::default().style(bg_style), area);

    let chunks = Layout::default()
        .direction(ratatui::layout::Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);

    let marker = if is_selected { " ▸" } else { "  " };
    let name_span = Span::styled(
        format!("{marker}{name}"),
        if is_selected {
            Style::default()
                .fg(theme::ACCENT)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::TEXT)
        },
    );

    let mut row_spans = vec![name_span];
    if !is_selected || buttons.is_empty() {
        row_spans.push(Span::styled("  —  ", theme::item_hint()));
        row_spans.push(Span::styled(desc, theme::item_hint()));
    } else {
        for (bi, (_, label)) in buttons.iter().enumerate() {
            row_spans.push(Span::styled("   ", Style::default()));
            let btn_style = if bi == hovered_btn {
                theme::button_hover()
            } else {
                theme::button_normal()
            };
            row_spans.push(Span::styled(format!("[{label}]"), btn_style));
        }
    }

    f.render_widget(Paragraph::new(Line::from(row_spans)), chunks[0]);

    if let Some(lines) = extra {
        let info_area = Layout::default()
            .constraints([Constraint::Min(0)])
            .horizontal_margin(4)
            .split(chunks[1]);
        f.render_widget(Paragraph::new(Text::from(lines)), info_area[0]);
    }
}

/// 按实际终端列宽拆行，保留中文、组合字符和长路径。每行直接借用原文。
fn display_rows(text: &str, width: u16) -> Vec<&str> {
    let width = usize::from(width.max(1));
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        let span = Span::raw(line);
        if span.width() <= width {
            rows.push(line);
            continue;
        }
        let (mut start, mut columns) = (0, 0);
        for (end, part) in line.grapheme_indices(true) {
            let size = Span::raw(part).width();
            if columns + size > width && end > start {
                rows.push(&line[start..end]);
                start = end;
                columns = 0;
            }
            columns += size;
        }
        rows.push(&line[start..]);
    }
    rows
}

fn log_style(line: &str) -> Style {
    if line.contains('✗') || line.contains("失败") || line.contains("Error") {
        theme::mini_log_error()
    } else if line.contains('⚠') {
        Style::default().fg(theme::YELLOW)
    } else if line.contains('✓') || line.contains("成功") {
        theme::mini_log_success()
    } else if line.starts_with("——") {
        Style::default().fg(theme::CYAN)
    } else {
        theme::mini_log_info()
    }
}

/// 完整日志按显示行从末尾滚动。底部预览只需排版最近的几条。
pub fn draw_log(f: &mut Frame, area: Rect, log: &[String], offset: Option<&mut usize>, lang: Lang) {
    if area.is_empty() {
        return;
    }
    let full = offset.is_some();
    let block = if full {
        draw_content_block(i18n::tr("section.log", lang), true)
    } else {
        Block::default()
            .borders(Borders::TOP)
            .border_style(theme::border_default())
            .style(Style::default().bg(theme::BG))
    };
    let inner = block.inner(area);
    let visible = usize::from(inner.height);
    let start = if full {
        0
    } else {
        log.len().saturating_sub(visible)
    };
    let mut rows = Vec::new();
    for line in &log[start..] {
        let style = log_style(line);
        rows.extend(
            display_rows(line, inner.width)
                .into_iter()
                .map(|row| Line::styled(row, style)),
        );
    }
    let mut end = rows.len();
    let mut block = block;
    if let Some(offset) = offset {
        *offset = (*offset).min(rows.len().saturating_sub(visible));
        end -= *offset;
        if !rows.is_empty() {
            block = block.title_top(Line::from(format!(" {end}/{} ", rows.len())).right_aligned());
        }
    }
    f.render_widget(block, area);
    if full && log.is_empty() {
        f.render_widget(
            Paragraph::new(i18n::tr("tui.log.empty", lang))
                .style(theme::item_hint())
                .alignment(Alignment::Center),
            inner,
        );
        return;
    }
    let first = end.saturating_sub(visible);
    let lines: Vec<_> = rows.drain(first..end).collect();
    f.render_widget(Paragraph::new(lines), inner);
}

/// 必须完整显示目标路径或证书指纹后才能确认。
pub fn draw_confirm_overlay(
    f: &mut Frame,
    parent: Rect,
    title: &str,
    message: &str,
    hint: &str,
    resize: &str,
) -> bool {
    let w = parent.width.min(82);
    let rows = display_rows(message, w.saturating_sub(4));
    let fits = rows.len() + 4 <= usize::from(parent.height)
        && Span::raw(hint).width() + 4 <= usize::from(w);
    let (rows, hint) = if fits {
        (rows, hint)
    } else {
        (display_rows(resize, w.saturating_sub(4)), "Esc")
    };
    let h = parent.height.min((rows.len() + 4) as u16);
    let x = parent.x + (parent.width - w) / 2;
    let y = parent.y + (parent.height - h) / 2;
    let popup = Rect::new(x, y, w, h);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::overlay_border())
        .title(format!(" {title} "))
        .title_bottom(Line::from(format!(" {hint} ")).centered())
        .style(theme::overlay_bg());
    f.render_widget(Clear, popup);
    f.render_widget(block, popup);
    let inner = popup.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });
    let lines: Vec<_> = rows.into_iter().map(Line::from).collect();
    f.render_widget(Paragraph::new(lines).style(theme::overlay_bg()), inner);
    fits
}

pub fn draw_input_overlay(f: &mut Frame, parent: Rect, title: &str, buffer: &str, hint: &str) {
    let w = 52u16;
    let h = 6u16;
    let x = parent.x + (parent.width.saturating_sub(w)) / 2;
    let y = parent.y + (parent.height.saturating_sub(h)) / 2;
    let popup = Rect::new(x, y, w.min(parent.width), h.min(parent.height));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::overlay_border())
        .title(format!(" {title} "))
        .style(theme::overlay_bg());

    f.render_widget(Clear, popup);
    f.render_widget(block, popup);
    let inner = popup.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });

    let display = format!("▸ {buffer}{}", if buffer.is_empty() { "█" } else { "" });
    f.render_widget(
        Paragraph::new(display).style(theme::overlay_bg()),
        Rect::new(inner.x + 1, inner.y, inner.width.saturating_sub(2), 1),
    );

    f.render_widget(
        Paragraph::new(hint)
            .style(theme::item_hint())
            .alignment(Alignment::Center),
        Rect::new(inner.x, inner.y + 2, inner.width, 1),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_keeps_character_boundaries_and_explicit_empty_lines() {
        assert_eq!(display_rows("A中B\r\n\nC", 3), ["A中", "B", "", "C"]);
        assert_eq!(display_rows("a\u{301}b", 1), ["a\u{301}", "b"]);
        let text = "\t互联地区\t（测试）";
        assert_eq!(display_rows(text, 4).concat(), text);
    }
}
