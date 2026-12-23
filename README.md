# PasarguardBot

[![Rust](https://img.shields.io/badge/Rust-2024-b7410e?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/License-AGPL--3.0%20%2B%20Commons%20Clause-orange)](LICENSE)
[![Docs](https://img.shields.io/badge/Docs-GitHub%20Pages-blue?logo=github)](https://amirkenzo.github.io/PasarguardBot/)

ربات فروش وی‌پی‌ان برای پنل‌های پاسارگارد، NX و سنایی (3x-ui).

**[مستندات کامل (فارسی)](https://amirkenzo.github.io/PasarguardBot/)**

> [!IMPORTANT]
> **این ربات کاملا رایگان است.** اگر کسی آن را به شما فروخته، کلاهبرداری شده‌اید.
> نسخه رسمی فقط از همین گیت‌هاب و کانال [@CodeByAK](https://t.me/CodeByAK) منتشر می‌شود؛ فروشنده را در کانال گزارش دهید.

## پنل‌های پشتیبانی‌شده

| پنل | نسخه | امکانات |
|---|---|---|
| [پاسارگارد](https://github.com/PasarGuard/panel) | `5.6.0` | فروش و مدیریت کاربر، نمایندگی، وبهوک، نمودار مصرف |
| [NX](https://github.com/nx-panel) | `0.4.0` | فروش و مدیریت کاربر، وبهوک، نمودار مصرف |
| [سنایی (3x-ui)](https://github.com/MHSanaei/3x-ui) | `3.13.0` | فروش و مدیریت کاربر |

نسخه‌های جدیدتر معمولاً کار می‌کنند، ولی نسخه‌های قدیمی‌تر ممکن است بعضی بخش‌ها را نداشته باشند.

## نصب سریع (لینوکس)

```bash
bash <(curl -fsSL https://raw.githubusercontent.com/AmirKenzo/PasarguardBot/main/scripts/pasarguardbot.sh)
```

بعد از نصب: `pasarguardbot`

## وب‌اپ (Telegram Mini App)

یک پنل کاربری وب برای مشتریان (مشاهده سرویس‌ها، تمدید، شارژ کیف پول) در مسیر [`frontend/`](frontend/) قرار دارد. برای راه‌اندازی و بیلد به [`frontend/README.md`](frontend/README.md) مراجعه کنید؛ در بیلد Docker به‌صورت خودکار ساخته می‌شود.

<p align="center">
  <img src=".github/assets/webapp-user.png" alt="وب‌اپ کاربر" width="100%">
</p>

<p align="center">
  <img src=".github/assets/webapp-admin.png" alt="پنل مدیریت" width="100%">
</p>

## لایسنس

[GNU AGPL-3.0 + Commons Clause](LICENSE)

- استفاده از ربات برای فروش وی‌پی‌ان خودتان **آزاد است**.
- فروش، اجاره یا فروش نصب و هاست خود ربات (با یا بدون تغییر) بدون اجازه کتبی **ممنوع است**.
- نام «PasarguardBot» و لوگو آن بدون اجازه قابل استفاده نیست.
