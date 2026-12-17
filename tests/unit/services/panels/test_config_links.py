import base64
import json

from app.services.panels.config_links import (
    config_link_display_name,
    drop_placeholder_links,
    telegram_proxy_open_url,
)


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


def test_drop_placeholder_links() -> None:
    vmess_body = base64.b64encode(json.dumps({"add": "127.0.0.1", "port": 1, "ps": "info"}).encode()).decode()
    links = [
        "vless://uuid@0.0.0.0:443?type=tcp#66D",
        "trojan://pw@127.0.0.1:1#Total",
        f"vmess://{vmess_body}",
        "tg://proxy?server=1.2.3.4&port=443&secret=ee00",
        "vless://uuid@real.example.com:443#Paris",
    ]
    assert drop_placeholder_links(links) == links[3:]


def test_drop_placeholder_links_keeps_list_when_only_placeholders() -> None:
    links = ["vless://uuid@0.0.0.0:443#expired"]
    assert drop_placeholder_links(links) == links
