"""Button labels per language: the admin's own label first, then the packaged one."""

from __future__ import annotations

from typing import TYPE_CHECKING

from app.i18n import DEFAULT_LANGUAGE, t, translation
from app.utils.text.glass import glass_text, unglass_text

if TYPE_CHECKING:
    from app.db.models.keyboards import KeyboardButton

_GATEWAY_PREFIX = "in.balance."


def packaged_button_label(key: str, lang: str) -> str | None:
    """The built-in label of ``key`` in exactly this language."""
    label = translation(f"buttons.{key}", lang)
    if label is None and key.startswith(_GATEWAY_PREFIX):
        from app.services.payments.ir_gateways.providers import GATEWAYS

        for provider in GATEWAYS.values():
            if key == f"{_GATEWAY_PREFIX}{provider.key}":
                return t("button_templates.gateway_payment", lang, emoji=provider.emoji, title=provider.title)
    return label


def button_label(button: KeyboardButton | None, key: str, default: str, lang: str) -> str:
    """The label to draw for ``lang``.

    ``button_text`` is the default language's label and ``button_text_en`` the English one. The
    glassy look is brackets inside the default label, so the English one is stored plain and takes it over.
    """
    base = button.button_text if button and button.button_text else default
    if lang == DEFAULT_LANGUAGE:
        return base
    label = button.button_text_en if button and button.button_text_en else packaged_button_label(key, lang)
    if label is None:
        return base
    return glass_text(label) if unglass_text(base) != base.strip() else label
