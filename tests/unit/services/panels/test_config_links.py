from app.services.panels.config_links import config_link_display_name, telegram_proxy_open_url


def test_fragment_name() -> None:
    assert config_link_display_name("vless://uuid@host:443#My%20Config", 0) == "My Config"


def test_fallback_name() -> None:
    assert config_link_display_name("vless://uuid@host", 2) == "Config 3"


def test_telegram_proxy_name() -> None:
    link = "tg://proxy?server=1.2.3.4&port=443&secret=ee00"
    assert config_link_display_name(link, 49) == "Telegram Proxy (1.2.3.4:443)"


def test_telegram_proxy_open_url() -> None:
    link = "tg://proxy?server=1.2.3.4&port=443&secret=ee00"
    assert telegram_proxy_open_url(link) == "https://t.me/proxy?server=1.2.3.4&port=443&secret=ee00"
    assert telegram_proxy_open_url("vless://uuid@host#x") is None
