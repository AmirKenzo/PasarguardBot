"""TELEGRAM_PROXY_URL parsing for the Telethon client."""

import pytest

from app.utils.network.telegram_proxy import parse_telegram_proxy


def test_empty_means_direct():
    assert parse_telegram_proxy("") is None
    assert parse_telegram_proxy("   ") is None
    assert parse_telegram_proxy(None) is None


def test_socks5_with_credentials():
    proxy = parse_telegram_proxy("socks5://user:p%40ss@127.0.0.1:1080")
    assert proxy == {
        "proxy_type": "socks5",
        "addr": "127.0.0.1",
        "port": 1080,
        "rdns": True,
        "username": "user",
        "password": "p@ss",
    }


def test_socks5h_maps_to_socks5():
    proxy = parse_telegram_proxy("socks5h://10.0.0.1:1080")
    assert proxy["proxy_type"] == "socks5"
    assert proxy["addr"] == "10.0.0.1"
    assert proxy["port"] == 1080
    assert "username" not in proxy


def test_bare_host_port_defaults_to_socks5():
    proxy = parse_telegram_proxy("127.0.0.1:1080")
    assert proxy["proxy_type"] == "socks5"
    assert proxy["port"] == 1080


def test_socks4_and_http():
    assert parse_telegram_proxy("socks4://127.0.0.1:1080")["proxy_type"] == "socks4"
    assert parse_telegram_proxy("http://127.0.0.1:8080")["proxy_type"] == "http"


def test_mtproxy_secret():
    proxy = parse_telegram_proxy("mtproxy://abcdef0123456789@127.0.0.1:443")
    assert proxy == {
        "proxy_type": "mtproxy",
        "addr": "127.0.0.1",
        "port": 443,
        "secret": "abcdef0123456789",
    }


def test_mtproxy_requires_secret():
    with pytest.raises(ValueError, match="secret"):
        parse_telegram_proxy("mtproxy://127.0.0.1:443")


def test_unsupported_scheme():
    with pytest.raises(ValueError, match="unsupported scheme"):
        parse_telegram_proxy("ftp://127.0.0.1:21")


def test_missing_port():
    with pytest.raises(ValueError, match="host and port"):
        parse_telegram_proxy("socks5://127.0.0.1")
