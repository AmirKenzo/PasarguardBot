use std::io::Cursor;
use std::sync::Arc;

use image::{ImageBuffer, ImageFormat, Luma};
use pgb_core::send_queue::Button;
use pgb_telegram::{FileMessage, FileSource, ParseMode};
use qrcode::{Color, EcLevel, QrCode};

use crate::Ctx;
use crate::payments::support::send_text;

pub const TELEGRAM_CAPTION_LIMIT: usize = 1024;
pub const TELEGRAM_MESSAGE_LIMIT: usize = 4096;
const BOX_SIZE: usize = 10;
const BORDER: usize = 4;

pub fn create_qr_code(text: &str) -> anyhow::Result<Vec<u8>> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::L)?;
    let modules = code.width();
    let colors = code.to_colors();
    let side = (modules + 2 * BORDER) * BOX_SIZE;
    let image = ImageBuffer::from_fn(side as u32, side as u32, |x, y| {
        let column = (x as usize / BOX_SIZE).checked_sub(BORDER);
        let row = (y as usize / BOX_SIZE).checked_sub(BORDER);
        let dark = match (column, row) {
            (Some(c), Some(r)) if c < modules && r < modules => colors[r * modules + c] == Color::Dark,
            _ => false,
        };
        Luma([if dark { 0u8 } else { 255u8 }])
    });
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png)?;
    Ok(png.into_inner())
}

pub fn split_telegram_text(text: &str, limit: usize) -> Vec<String> {
    if text.chars().count() <= limit {
        return vec![text.to_string()];
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    for line in text.split_inclusive('\n') {
        let line_len = line.chars().count();
        if line_len > limit {
            if !current.is_empty() {
                chunks.push(current.trim_end().to_string());
                current.clear();
            }
            let chars: Vec<char> = line.chars().collect();
            for piece in chars.chunks(limit) {
                chunks.push(piece.iter().collect::<String>().trim_end().to_string());
            }
            continue;
        }
        if current.chars().count() + line_len > limit {
            if !current.is_empty() {
                chunks.push(current.trim_end().to_string());
            }
            current = line.to_string();
        } else {
            current.push_str(line);
        }
    }
    if !current.is_empty() {
        chunks.push(current.trim_end().to_string());
    }
    if chunks.is_empty() {
        chunks.push(text.chars().take(limit).collect());
    }
    chunks
}

pub async fn send_photo_and_text(
    ctx: &Ctx,
    chat: i64,
    png: Vec<u8>,
    file_name: String,
    text: &str,
    short_caption: &str,
    buttons: Option<Vec<Vec<Button>>>,
) -> anyhow::Result<()> {
    let fits = text.chars().count() <= TELEGRAM_CAPTION_LIMIT;
    let caption = if fits { text } else { short_caption };
    let mut message = FileMessage::new(
        FileSource::Bytes {
            name: Some(file_name),
            data: Arc::new(png),
        },
        caption,
        ParseMode::CustomMarkdown,
    );
    if let Some(rows) = &buttons {
        message.buttons = pgb_telegram::buttons::from_buttons(rows)?;
    }
    ctx.tg.send_file(chat, &message).await?;
    if fits {
        return Ok(());
    }
    for chunk in split_telegram_text(text, TELEGRAM_MESSAGE_LIMIT) {
        send_text(ctx, chat, &chunk, ParseMode::CustomMarkdown, None).await?;
    }
    Ok(())
}
