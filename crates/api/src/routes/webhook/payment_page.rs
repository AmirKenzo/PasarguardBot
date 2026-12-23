use pgb_core::i18n::{fa, fa_with};
use std::sync::OnceLock;

use pgb_domain::pyfmt::fmt_int_commas;
use pgb_services::Ctx;

use super::helpers::html_escape;
use crate::response::Reply;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Success,
    Warning,
    Danger,
}

impl Tone {
    fn var(self) -> &'static str {
        match self {
            Self::Success => "var(--success)",
            Self::Warning => "var(--warning)",
            Self::Danger => "var(--danger)",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Success => r#"<path d="M20 6 9 17l-5-5"/>"#,
            Self::Warning => r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#,
            Self::Danger => r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#,
        }
    }
}

const STYLE: &str = r#"
:root{--bg:244 245 249;--surface:255 255 255;--text:16 19 28;--muted:100 106 124;--border:15 23 42;
--primary:59 130 246;--success:22 163 74;--warning:217 119 6;--danger:220 38 38;color-scheme:light}
@media (prefers-color-scheme:dark){:root{--bg:10 12 20;--surface:19 21 34;--text:241 242 247;--muted:150 156 176;
--border:255 255 255;--primary:96 165 250;--success:74 222 128;--warning:251 191 36;--danger:248 113 113;
color-scheme:dark}}
*{box-sizing:border-box;margin:0;padding:0}
body{min-height:100vh;min-height:100dvh;display:flex;align-items:center;justify-content:center;padding:24px 16px;
font-family:"Estedad",Tahoma,system-ui,sans-serif;background:rgb(var(--bg));color:rgb(var(--text));
background-image:radial-gradient(circle at 50% 0,rgb(var(--tone)/.14),transparent 60%)}
.card{width:100%;max-width:400px;background:rgb(var(--surface));border:1px solid rgb(var(--border)/.08);
border-radius:24px;padding:32px 22px 22px;text-align:center;box-shadow:0 20px 50px -20px rgb(0 0 0/.25);
animation:rise .45s cubic-bezier(.2,.8,.2,1) both}
.icon{width:76px;height:76px;margin:0 auto 18px;border-radius:50%;display:grid;place-items:center;
background:rgb(var(--tone)/.12);box-shadow:0 0 0 8px rgb(var(--tone)/.06);animation:pop .5s .15s both}
.icon svg{width:38px;height:38px;stroke:rgb(var(--tone));fill:none;stroke-width:2.6;stroke-linecap:round;
stroke-linejoin:round}
h1{font-size:20px;font-weight:800;margin-bottom:8px}
.lead{font-size:14px;line-height:1.9;color:rgb(var(--muted))}
.amount{margin:20px 0 4px;font-size:30px;font-weight:800;letter-spacing:-.5px;color:rgb(var(--tone))}
.amount small{font-size:14px;font-weight:500;color:rgb(var(--muted));margin-inline-start:4px}
.badge{display:inline-block;margin-top:12px;padding:4px 12px;border-radius:999px;font-size:12px;font-weight:600;
background:rgb(var(--primary)/.12);color:rgb(var(--primary))}
.details{margin:22px 0 4px;border:1px solid rgb(var(--border)/.08);border-radius:16px;overflow:hidden;text-align:start}
.row{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:12px 14px;font-size:13px}
.row+.row{border-top:1px dashed rgb(var(--border)/.1)}
.row span{color:rgb(var(--muted))}
.row b{font-weight:600;direction:ltr;unicode-bidi:plaintext;display:flex;align-items:center;gap:8px}
.copy{border:0;cursor:pointer;font:inherit;font-size:11px;padding:3px 8px;border-radius:8px;
background:rgb(var(--primary)/.1);color:rgb(var(--primary))}
.note{margin-top:16px;padding:12px;border-radius:14px;font-size:12px;line-height:1.9;text-align:start;
background:rgb(var(--warning)/.1);color:rgb(var(--warning))}
.actions{display:grid;gap:10px;margin-top:22px}
.btn{display:block;padding:14px;border-radius:14px;font-size:15px;font-weight:700;text-decoration:none;
transition:transform .15s,opacity .15s}
.btn:active{transform:scale(.98)}
.btn-primary{background:rgb(37 99 235);color:#fff;box-shadow:0 8px 20px -8px rgb(37 99 235/.7)}
.btn-ghost{background:rgb(var(--border)/.05);color:rgb(var(--text))}
.foot{margin-top:18px;font-size:11px;color:rgb(var(--muted));display:flex;align-items:center;justify-content:center;
gap:6px}
.foot svg{width:13px;height:13px;stroke:currentColor;fill:none;stroke-width:2}
@keyframes rise{from{opacity:0;transform:translateY(16px)}to{opacity:1;transform:none}}
@keyframes pop{from{opacity:0;transform:scale(.6)}to{opacity:1;transform:none}}
@media (prefers-reduced-motion:reduce){.card,.icon{animation:none}}
"#;

const SCRIPT: &str = r#"
document.querySelectorAll('[data-copy]').forEach(function(b){b.addEventListener('click',function(){
var v=b.getAttribute('data-copy');var done=function(){var t=b.textContent;b.textContent='{copied}';
setTimeout(function(){b.textContent=t},1500)};
if(navigator.clipboard){navigator.clipboard.writeText(v).then(done)}else{var i=document.createElement('input');
i.value=v;document.body.appendChild(i);i.select();document.execCommand('copy');i.remove();done()}})});
"#;

#[derive(Debug, Clone)]
pub struct ResultView {
    pub tone: Tone,
    pub title: String,
    pub lead: String,
    pub amount: Option<i64>,
    pub rows: Vec<(String, String, bool)>,
    pub note: Option<String>,
    pub sandbox: bool,
    pub retry: bool,
}

impl ResultView {
    pub fn new(tone: Tone, title: impl Into<String>, lead: impl Into<String>) -> Self {
        Self {
            tone,
            title: title.into(),
            lead: lead.into(),
            amount: None,
            rows: Vec::new(),
            note: None,
            sandbox: false,
            retry: false,
        }
    }
}

pub async fn bot_link(ctx: &Ctx) -> Option<String> {
    static BOT_USERNAME: OnceLock<String> = OnceLock::new();
    let username = match BOT_USERNAME.get() {
        Some(username) => username.clone(),
        None => match ctx.tg.get_me().await {
            Ok(me) => BOT_USERNAME
                .get_or_init(|| me.username.unwrap_or_default())
                .clone(),
            Err(err) => {
                tracing::warn!("Could not resolve the bot username for the payment result page: {err}");
                return None;
            }
        },
    };
    (!username.is_empty()).then(|| format!("https://t.me/{username}"))
}

pub async fn return_links(ctx: &Ctx) -> Vec<(String, String)> {
    let mut links = Vec::new();
    if let Some(link) = bot_link(ctx).await {
        links.push((fa("payment_page.back_to_bot").to_string(), link));
    }
    let webapp_url = &ctx.app.config.webapp_url;
    if !webapp_url.is_empty() {
        links.push((fa("payment_page.back_to_webapp").to_string(), webapp_url.clone()));
    }
    links
}

pub fn render_result_page(view: &ResultView, links: &[(String, String)], gateway_name: &str) -> Reply {
    let esc = html_escape;
    let amount = view
        .amount
        .map(|amount| {
            format!(
                r#"<p class="amount">{}<small>{}</small></p>"#,
                fmt_int_commas(amount),
                fa("payment_page.toman")
            )
        })
        .unwrap_or_default();
    let badge = if view.sandbox {
        format!(r#"<span class="badge">{}</span>"#, fa("payment_page.sandbox"))
    } else {
        String::new()
    };
    let rows: String = view
        .rows
        .iter()
        .map(|(label, value, copy)| {
            let button = if *copy {
                format!(
                    r#"<button class="copy" type="button" data-copy="{}">{}</button>"#,
                    esc(value),
                    fa("payment_page.copy")
                )
            } else {
                String::new()
            };
            format!(
                r#"<div class="row"><span>{}</span><b>{}{button}</b></div>"#,
                esc(label),
                esc(value)
            )
        })
        .collect();
    let details = if rows.is_empty() {
        String::new()
    } else {
        format!(r#"<div class="details">{rows}</div>"#)
    };
    let note = match view.note.as_deref().filter(|note| !note.is_empty()) {
        Some(note) => format!(r#"<p class="note">{}</p>"#, esc(note)),
        None => String::new(),
    };
    let mut buttons = Vec::new();
    if view.retry {
        buttons.push(format!(
            r#"<a class="btn btn-primary" href="">{}</a>"#,
            fa("payment_page.check_again")
        ));
    }
    for (index, (label, url)) in links.iter().enumerate() {
        let style = if index == 0 && !view.retry {
            "btn-primary"
        } else {
            "btn-ghost"
        };
        buttons.push(format!(
            r#"<a class="btn {style}" href="{}">{}</a>"#,
            esc(url),
            esc(label)
        ));
    }
    let title = esc(&view.title);
    let content = format!(
        r#"<!doctype html>
<html lang="fa" dir="rtl"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="robots" content="noindex">
<title>{title}</title>
<link rel="preconnect" href="https://fonts.googleapis.com">
<link href="https://fonts.googleapis.com/css2?family=Estedad:wght@400;500;600;700;800&display=swap"
 rel="stylesheet" media="print" onload="this.media='all'">
<style>:root{{--tone:{tone}}}{STYLE}</style></head>
<body><main class="card">
<div class="icon"><svg viewBox="0 0 24 24" aria-hidden="true">{icon}</svg></div>
<h1>{title}</h1><p class="lead">{lead}</p>
{amount}{badge}{details}{note}
<div class="actions">{buttons}</div>
<p class="foot"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="5" y="11" width="14" height="10" rx="2"/>
<path d="M8 11V7a4 4 0 0 1 8 0v4"/></svg>{secured_by}</p>
</main><script>{script}</script></body></html>"#,
        tone = view.tone.var(),
        icon = view.tone.icon(),
        lead = esc(&view.lead),
        buttons = buttons.concat(),
        secured_by = fa_with("payment_page.secured_by", &[("gateway", &esc(gateway_name))]),
        script = SCRIPT.replace("{copied}", fa("payment_page.copied")),
    );
    Reply::html(content).header("cache-control", "no-store")
}
