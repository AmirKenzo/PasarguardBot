"""Telegram (Telethon) connection proxy parsed from a single URL.

Telethon accepts a ``proxy`` dict when the client is built::

    TelegramClient(
        session,
        api_id,
        api_hash,
        proxy={
            "proxy_type": "socks5",
            "addr": "127.0.0.1",
            "port": 1080,
            "username": None,
            "password": None,
            "rdns": True,
        },
    )

SOCKS support needs the optional ``python-socks[asyncio]`` package; MTProto
proxies need only the secret. Everything is driven by ``TELEGRAM_PROXY_URL`` so
operators never touch code.

This module deliberately avoids importing ``app.logger`` (or anything under
``app``) because it is imported from ``app/__init__.py`` while the package is
still initialising — importing the logger there would create a circular import.
"""

from __future__ import annotations

from urllib.parse import unquote, urlparse

# socks5h is the same transport as socks5; the trailing "h" only documents that
# DNS is resolved on the proxy side (which is what we always want here).
_SUPPORTED_SCHEMES = frozenset({"socks5", "socks5h", "socks4", "http", "https", "mtproxy"})
_SOCKS_SCHEMES = frozenset({"socks4", "socks5"})


def parse_telegram_proxy(raw: str) -> dict | None:
    """Return a Telethon ``proxy`` dict, or ``None`` when no proxy is configured.

    Accepted forms (``TELEGRAM_PROXY_URL``)::

        socks5://user:pass@127.0.0.1:1080
        socks5h://127.0.0.1:1080
        socks4://127.0.0.1:1080
        http://user:pass@127.0.0.1:8080
        https://127.0.0.1:8443
        mtproxy://<secret>@127.0.0.1:443

    A bare ``host:port`` is treated as ``socks5://host:port``.
    """
    raw = (raw or "").strip()
    if not raw:
        return None

    parsed = urlparse(raw if "://" in raw else f"socks5://{raw}")
    scheme = (parsed.scheme or "").lower()
    if scheme not in _SUPPORTED_SCHEMES:
        raise ValueError(f"TELEGRAM_PROXY_URL: unsupported scheme {scheme!r}; use one of {sorted(_SUPPORTED_SCHEMES)}")

    host, port = parsed.hostname, parsed.port
    if not host or not port:
        raise ValueError("TELEGRAM_PROXY_URL: host and port are required")

    if scheme == "mtproxy":
        # mtproxy://<secret>@host:port — the secret lives in the userinfo slot.
        secret = unquote(parsed.username or parsed.password or "")
        if not secret:
            raise ValueError("TELEGRAM_PROXY_URL: mtproxy needs a secret (mtproxy://<secret>@host:port)")
        return {"proxy_type": "mtproxy", "addr": host, "port": port, "secret": secret}

    proxy: dict = {
        "proxy_type": "socks5" if scheme == "socks5h" else scheme,
        "addr": host,
        "port": port,
        # Resolve DNS on the proxy side — required to reach Telegram behind filtering.
        "rdns": True,
    }
    if parsed.username:
        proxy["username"] = unquote(parsed.username)
    if parsed.password:
        proxy["password"] = unquote(parsed.password)
    return proxy


def ensure_proxy_support(proxy: dict | None) -> None:
    """Fail fast with a readable message when SOCKS is configured but python-socks is missing."""
    if not proxy or proxy.get("proxy_type") not in _SOCKS_SCHEMES:
        return
    try:
        import python_socks  # noqa: F401
    except ImportError as exc:  # pragma: no cover - depends on install state
        raise RuntimeError(
            "TELEGRAM_PROXY_URL uses a SOCKS proxy but 'python-socks[asyncio]' is not installed. "
            "Run: uv add 'python-socks[asyncio]'"
        ) from exc
