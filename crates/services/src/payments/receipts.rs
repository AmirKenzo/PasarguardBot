use std::io::Cursor;
use std::sync::Arc;

use pgb_core::i18n::fa;
use pgb_core::send_queue::Button;
use pgb_domain::models::{Settings, Transaction, User};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::manual_auto_approve_rules::{self as rules, WEBAPP_RECEIPT_TAG};
use pgb_domain::repo::{
    log_channels, receipt_hash, settings as settings_repo, transactions, user as user_repo,
};
use pgb_telegram::{FileMessage, FileSource, ParseMode};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use super::manual_card_log::format_status_line;
use crate::{Ctx, LogText};

pub const LOG_MANUAL_CARD: &str = "manual_card";

const RECEIPT_MAX_BYTES: usize = 10 * 1024 * 1024;
const CONTENT_HASH_MAX_SIZE: u32 = 512;
// A small file can decode to 512 MB of pixels, so receipts are decoded one at a time.
static HASH_SLOT: Semaphore = Semaphore::const_new(1);
const IMAGE_EXTENSIONS: [&str; 7] = [".jpg", ".jpeg", ".png", ".webp", ".gif", ".heic", ".heif"];

pub fn phone_verify_required(settings: &Settings, user: Option<&User>) -> bool {
    let verify = settings
        .get("pay_phone_verify")
        .is_none_or(|value| crate::payments::support::truthy(&value));
    verify && user.and_then(|u| u.number.as_deref()).is_none_or(str::is_empty)
}

pub fn transaction_review_buttons(tx_id: i64) -> Vec<Vec<Button>> {
    vec![
        vec![
            Button::callback(
                fa("admin_wallets.confirm_button"),
                format!("confirm_transaction:{tx_id}").as_bytes(),
            ),
            Button::callback(
                fa("receipt_review.reject_button"),
                format!("reject_transaction:{tx_id}").as_bytes(),
            ),
        ],
        vec![Button::callback(
            fa("receipt_review.fix_amount_button"),
            format!("request_receipt_fix:{tx_id}").as_bytes(),
        )],
        vec![Button::callback(
            fa("receipt_review.card_mismatch_button"),
            format!("report_card_mismatch:{tx_id}").as_bytes(),
        )],
    ]
}

pub fn looks_like_image(filename: Option<&str>, content_type: Option<&str>) -> bool {
    let filename = filename.unwrap_or("").to_lowercase();
    let content_type = content_type.unwrap_or("").to_lowercase();
    content_type.starts_with("image/") || IMAGE_EXTENSIONS.iter().any(|ext| filename.ends_with(ext))
}

pub fn read_receipt_image(
    filename: Option<&str>,
    content_type: Option<&str>,
    data: &[u8],
) -> Result<Vec<u8>, &'static str> {
    if !looks_like_image(filename, content_type) {
        return Err(fa("api_tonpays.not_an_image"));
    }
    if data.is_empty() || data.len() > RECEIPT_MAX_BYTES {
        return Err(fa("receipt_review.image_too_large"));
    }
    Ok(data.to_vec())
}

fn compute_receipt_phash(data: &[u8]) -> Option<String> {
    let decoded = image::ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?
        .decode();
    let image = match decoded {
        Ok(image) => image,
        Err(err) => {
            tracing::warn!("Receipt image could not be hashed: {err}");
            return None;
        }
    };
    let rgb = pil_rgb(image);
    let (width, height) = rgb.dimensions();
    let longest = width.max(height);
    if longest <= CONTENT_HASH_MAX_SIZE {
        return Some(hex::encode(Sha256::digest(rgb.as_raw())));
    }
    let ratio = f64::from(CONTENT_HASH_MAX_SIZE) / f64::from(longest);
    let new_width = (f64::from(width) * ratio) as u32;
    let new_height = (f64::from(height) * ratio) as u32;
    if new_width == 0 || new_height == 0 {
        tracing::warn!("Receipt image could not be hashed: height and width must be > 0");
        return None;
    }
    let resized = pil_lanczos::resize(&rgb, new_width, new_height);
    Some(hex::encode(Sha256::digest(&resized)))
}

// Same pixels as PIL `convert("RGB")`: 16-bit colour keeps the high byte, 16-bit gray clamps.
fn pil_rgb(image: image::DynamicImage) -> image::RgbImage {
    use image::DynamicImage;
    let (width, height) = (image.width(), image.height());
    let from_pixels = |pixels: Vec<u8>| image::RgbImage::from_raw(width, height, pixels);
    let converted = match &image {
        DynamicImage::ImageRgb16(img) => from_pixels(img.as_raw().iter().map(|v| (v >> 8) as u8).collect()),
        DynamicImage::ImageRgba16(img) => from_pixels(
            img.as_raw()
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|px| [px[0], px[1], px[2]].map(|v| (v >> 8) as u8))
                .collect(),
        ),
        DynamicImage::ImageLuma16(img) => from_pixels(
            img.as_raw()
                .iter()
                .flat_map(|v| [(*v).min(255) as u8; 3])
                .collect(),
        ),
        DynamicImage::ImageLumaA16(img) => from_pixels(
            img.as_raw()
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|px| [(px[0] >> 8) as u8; 3])
                .collect(),
        ),
        _ => None,
    };
    converted.unwrap_or_else(|| image.to_rgb8())
}

// Must stay bit-exact with Pillow's 8-bit Lanczos: stored receipt hashes depend on it.
mod pil_lanczos {
    const PRECISION_BITS: u32 = 32 - 8 - 2;
    const SUPPORT: f64 = 3.0;

    fn sinc(x: f64) -> f64 {
        if x == 0.0 {
            return 1.0;
        }
        let x = x * std::f64::consts::PI;
        x.sin() / x
    }

    fn lanczos(x: f64) -> f64 {
        if (-SUPPORT..SUPPORT).contains(&x) {
            sinc(x) * sinc(x / 3.0)
        } else {
            0.0
        }
    }

    struct Coeffs {
        ksize: usize,
        bounds: Vec<(usize, usize)>,
        kk: Vec<i32>,
    }

    fn precompute(in_size: u32, out_size: u32) -> Coeffs {
        let scale = f64::from(in_size) / f64::from(out_size);
        let filterscale = scale.max(1.0);
        let support = SUPPORT * filterscale;
        let ksize = support.ceil() as usize * 2 + 1;
        let mut bounds = Vec::with_capacity(out_size as usize);
        let mut kk = vec![0i32; out_size as usize * ksize];
        let mut weights = vec![0f64; ksize];
        for xx in 0..out_size as usize {
            let center = (xx as f64 + 0.5) * scale;
            let ss = 1.0 / filterscale;
            let xmin = ((center - support + 0.5) as i64).max(0);
            let xmax = ((center + support + 0.5) as i64).min(i64::from(in_size)) - xmin;
            let (xmin, xmax) = (xmin as usize, xmax.max(0) as usize);
            let mut ww = 0.0;
            for (x, weight) in weights.iter_mut().enumerate().take(xmax) {
                let w = lanczos(((x + xmin) as f64 - center + 0.5) * ss);
                *weight = w;
                ww += w;
            }
            let k = &mut kk[xx * ksize..(xx + 1) * ksize];
            for (x, slot) in k.iter_mut().enumerate().take(xmax) {
                let mut w = weights[x];
                if ww != 0.0 {
                    w /= ww;
                }
                let scaled = w * f64::from(1u32 << PRECISION_BITS);
                *slot = if w < 0.0 {
                    (-0.5 + scaled) as i32
                } else {
                    (0.5 + scaled) as i32
                };
            }
            bounds.push((xmin, xmax));
        }
        Coeffs { ksize, bounds, kk }
    }

    fn clip8(value: i32) -> u8 {
        if value >= (1 << PRECISION_BITS << 8) {
            255
        } else if value <= 0 {
            0
        } else {
            (value >> PRECISION_BITS) as u8
        }
    }

    fn convolve(samples: impl Iterator<Item = u8>, k: &[i32]) -> u8 {
        let mut ss: i32 = 1 << (PRECISION_BITS - 1);
        for (sample, weight) in samples.zip(k) {
            ss = ss.wrapping_add(i32::from(sample).wrapping_mul(*weight));
        }
        clip8(ss)
    }

    pub fn resize(src: &image::RgbImage, out_w: u32, out_h: u32) -> Vec<u8> {
        let (in_w, in_h) = src.dimensions();
        let pixels = src.as_raw();
        let (mut data, mut width) = (pixels.clone(), in_w as usize);
        if out_w != in_w {
            let coeffs = precompute(in_w, out_w);
            let out_w = out_w as usize;
            let mut out = vec![0u8; out_w * in_h as usize * 3];
            for y in 0..in_h as usize {
                let row = &data[y * width * 3..(y + 1) * width * 3];
                for (xx, &(xmin, xmax)) in coeffs.bounds.iter().enumerate() {
                    let k = &coeffs.kk[xx * coeffs.ksize..xx * coeffs.ksize + xmax];
                    for c in 0..3 {
                        let samples = (xmin..xmin + xmax).map(|x| row[x * 3 + c]);
                        out[(y * out_w + xx) * 3 + c] = convolve(samples, k);
                    }
                }
            }
            data = out;
            width = out_w;
        }
        if out_h != in_h {
            let coeffs = precompute(in_h, out_h);
            let mut out = vec![0u8; width * out_h as usize * 3];
            for (yy, &(ymin, ymax)) in coeffs.bounds.iter().enumerate() {
                let k = &coeffs.kk[yy * coeffs.ksize..yy * coeffs.ksize + ymax];
                for x in 0..width {
                    for c in 0..3 {
                        let samples = (ymin..ymin + ymax).map(|y| data[(y * width + x) * 3 + c]);
                        out[(yy * width + x) * 3 + c] = convolve(samples, k);
                    }
                }
            }
            data = out;
        }
        data
    }
}

pub async fn register_receipt_hash(ctx: &Ctx, content: &[u8], user_id: i64) -> (bool, Option<String>) {
    if content.is_empty() {
        tracing::warn!("Receipt duplicate check skipped for user {user_id}: no image bytes");
        return (false, None);
    }
    let permit = HASH_SLOT.acquire().await.ok();
    let bytes = content.to_vec();
    let phash = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        compute_receipt_phash(&bytes)
    })
    .await
    .ok()
    .flatten();
    receipt_hash::register_receipt_phash(&ctx.app.db, phash.as_deref(), user_id).await
}

pub async fn send_receipt_file(
    ctx: &Ctx,
    target: (i64, Option<i64>),
    content: &[u8],
    filename: Option<&str>,
    caption: LogText,
    buttons: Option<Vec<Vec<Button>>>,
) -> anyhow::Result<Option<i32>> {
    let (chat_id, topic_id) = target;
    let file = FileSource::Bytes {
        name: Some(
            filename
                .filter(|n| !n.is_empty())
                .unwrap_or("receipt.jpg")
                .to_string(),
        ),
        data: Arc::new(content.to_vec()),
    };
    let caption = ctx.render_log_caption(caption).await;
    let mut message = FileMessage::new(file, caption, ParseMode::CustomMarkdown);
    message.reply_to = topic_id.and_then(|id| i32::try_from(id).ok());
    if let Some(rows) = buttons {
        message.buttons = pgb_telegram::buttons::from_buttons(&rows)?;
    }
    Ok(ctx.tg.send_file(chat_id, &message).await?)
}

pub fn duplicate_receipt_header() -> LogText {
    LogText::t("admin_logs.receipt_duplicate_header", &[])
}

pub fn duplicate_check_skipped_line() -> LogText {
    LogText::t("admin_logs.receipt_check_skipped", &[])
}

fn append_phone(log: &mut LogText, user: Option<&User>) {
    let number = user.and_then(|user| user.number.as_deref());
    if let Some(number) = number.filter(|number| !number.is_empty()) {
        log.append(&LogText::t("admin_logs.receipt_phone", &[("phone", &number)]));
    }
}

async fn log_duplicate_receipt(
    ctx: &Ctx,
    user_id: i64,
    amount: i64,
    content: &[u8],
    filename: Option<&str>,
) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let Some(target) =
        log_channels::resolve_send_target(db, LOG_MANUAL_CARD, ctx.app.config.log_channel).await?
    else {
        return Ok(());
    };
    let user = user_repo::read_user(db, user_id).await?;
    let mut log = duplicate_receipt_header();
    log.append(&LogText::t("admin_logs.receipt_user", &[("user_id", &user_id)]));
    let tag = format!(" {WEBAPP_RECEIPT_TAG}");
    log.push(&tag, &tag);
    append_phone(&mut log, user.as_ref());
    log.append(&LogText::t(
        "admin_logs.receipt_amount_entered",
        &[("amount", &fmt_int_commas(amount))],
    ));
    log.append(&LogText::t("admin_logs.receipt_duplicate_status", &[]));
    if let Err(err) = send_receipt_file(ctx, target, content, filename, log, None).await {
        tracing::warn!("Failed to log duplicate webapp receipt user={user_id}: {err}");
    }
    Ok(())
}

pub async fn is_duplicate_receipt(
    ctx: &Ctx,
    user_id: i64,
    amount: i64,
    content: &[u8],
    filename: Option<&str>,
) -> anyhow::Result<(bool, Option<String>)> {
    let (duplicate, phash) = register_receipt_hash(ctx, content, user_id).await;
    if duplicate {
        log_duplicate_receipt(ctx, user_id, amount, content, filename).await?;
    }
    Ok((duplicate, phash))
}

pub async fn post_manual_receipt(
    ctx: &Ctx,
    user_id: i64,
    tx: &Transaction,
    content: &[u8],
    filename: Option<&str>,
    duplicate_check_skipped: bool,
) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let settings = settings_repo::get_settings(db).await;
    let mut scheduled = tx.clone();
    let matched_rule = if settings.as_ref().is_some_and(|s| s.flag("manual_auto_confirm")) {
        rules::schedule_for_transaction(db, &mut scheduled, Some(true), duplicate_check_skipped).await?
    } else {
        None
    };
    let tx = transactions::get(db, tx.id).await?.unwrap_or(scheduled);

    let user = user_repo::read_user(db, user_id).await?;
    let approved =
        transactions::count_user_transactions(db, user_id, Some("approved"), Some("manual")).await?;
    let rejected =
        transactions::count_user_transactions(db, user_id, Some("rejected"), Some("manual")).await?;
    let auto_status = format_status_line(matched_rule.as_ref(), tx.auto_approve_at, approved);
    let mut caption = LogText::t(
        "admin_logs.manual_card",
        &[("tag", &format!(" {WEBAPP_RECEIPT_TAG}"))],
    );
    caption.append(&LogText::t("admin_logs.receipt_user", &[("user_id", &user_id)]));
    append_phone(&mut caption, user.as_ref());
    if let Some(user) = &user {
        caption.append(&LogText::t(
            "admin_logs.receipt_balance",
            &[("balance", &fmt_int_commas(user.amount.unwrap_or(0)))],
        ));
    }
    caption.append(&LogText::t(
        "admin_logs.receipt_amount_paid",
        &[("amount", &fmt_int_commas(tx.amount))],
    ));
    caption.push("\n", "\n");
    caption.append(&auto_status);
    if duplicate_check_skipped {
        caption.push("\n", "\n");
        caption.append(&duplicate_check_skipped_line());
    }
    caption.append(&LogText::t(
        "admin_logs.receipt_manual_counts",
        &[("approved", &approved), ("rejected", &rejected)],
    ));
    let Some(target) =
        log_channels::resolve_send_target(db, LOG_MANUAL_CARD, ctx.app.config.log_channel).await?
    else {
        return Ok(());
    };
    let buttons = transaction_review_buttons(tx.id);
    if let Some(message_id) =
        send_receipt_file(ctx, target, content, filename, caption, Some(buttons)).await?
    {
        transactions::update(
            db,
            tx.id,
            vec![
                ("message_id", i64::from(message_id).into()),
                ("message_chat_id", target.0.into()),
            ],
        )
        .await?;
    }
    Ok(())
}
