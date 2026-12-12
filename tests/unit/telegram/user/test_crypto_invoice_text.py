"""The crypto top-up invoice is an editable bot text with toman labels."""

from __future__ import annotations

import re

import pytest
from telethon.extensions import markdown

from app.i18n import namespace
from app.services.billing.direct_pay_flow import fill_placeholders
from app.telegram.keyboards.texts import TEXT_KEYS_CONFIG
from app.telegram.user.balance import messages, texts
from app.utils.text.default_texts import BOT_TEXTS_NAMESPACE, default_bot_text

PLACEHOLDERS = {
    "coin": "USDT",
    "network": "TRC20",
    "order_id": "48213",
    "amount": 300000,
    "coin_rate": 105000,
    "usd_rate": 105000,
    "crypto_amount": "2.857143",
    "wallet": "TWalletAddressExample",
    "minutes": messages.INVOICE_TTL_SECONDS // 60,
}


def test_invoice_key_is_editable_in_crypto_section() -> None:
    entry = next(item for item in TEXT_KEYS_CONFIG["crypto_payment"] if item["key"] == "crypto_invoice")
    assert set(entry["placeholders"]) == set(PLACEHOLDERS)
    assert default_bot_text("crypto_invoice") == texts.CRYPTO_INVOICE_DEFAULT


@pytest.mark.parametrize("lang", ["fa", "en"])
def test_invoice_default_renders(lang: str) -> None:
    filled = fill_placeholders(default_bot_text("crypto_invoice", lang), **PLACEHOLDERS)
    assert "{" not in filled
    rendered, _ = markdown.parse(filled)
    assert "300,000" in rendered
    assert "2.857143" in rendered
    assert "TWalletAddressExample" in rendered
    assert "هزار" not in rendered
    assert len(rendered) <= 1024  # sent as a photo caption


@pytest.mark.parametrize("lang", ["fa", "en"])
def test_no_default_labels_a_toman_placeholder_as_thousands(lang: str) -> None:
    """Amounts filled into bot texts are full toman; "{price} هزار تومان" would read 1000x too high."""
    pattern = re.compile(r"\{\w+\}`?\s*\**\s*(هزار\s?تومان|thousand Toman)")
    offenders = [key for key, value in namespace(BOT_TEXTS_NAMESPACE, lang).items() if pattern.search(value)]
    assert offenders == []
