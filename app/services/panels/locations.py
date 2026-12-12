"""Which locations an invoice lists for a panel.

Each panel picks a mode:

* ``auto``   — the panel's nodes, filtered by the plan type's node prefixes (the
  long-standing behaviour, and the default). Names come from PasarGuard's
  lightweight node list (permission ``nodes.read_simple``), which carries no node
  secrets. If the bot's panel login may not list nodes, the section is hidden
  rather than filled with locations the panel never reported.
* ``manual`` — a text the admin writes for that panel, placed on the invoice
  exactly as sent: it replaces the template's whole locations section, label
  included, so the admin decides the wording and layout. An empty text falls
  back to the nodes so an invoice never shows a blank section by accident.
* ``hidden`` — no locations section at all.

The manual text lives in the bot texts table (key ``panel_locations_<code>``),
not on the panel row: bot texts keep the bot's markdown, so premium custom emoji
(``[🇩🇪](emoji/<id>)``) survive from the admin's message to the invoice. It is
only ever rendered as message text — never put in callback data, where
Telegram's 64-byte limit is easy to overflow with flag emoji.
"""

from __future__ import annotations

from dataclasses import dataclass

import httpx

from app import Kenzo
from app.db.crud.bot_texts import BotTextCRUD, panel_locations_text_key
from app.logger import get_logger
from app.services.panels.api_client import PasarguardAPI
from app.services.panels.nodes import filter_nodes_by_plan_type, format_node_name_for_display
from app.services.panels.settings import (
    LOCATIONS_MODE_AUTO,
    LOCATIONS_MODE_HIDDEN,
    LOCATIONS_MODE_MANUAL,
    LOCATIONS_MODES,
    parse_locations_value,
    subscription_settings,
)

logger = get_logger(__name__)

LOCATIONS_SEPARATOR = " ⌁ "
LOCATIONS_PLACEHOLDER = "{locations}"
LOCATIONS_TEXT_LANG = "fa"
LOCATIONS_TEXT_MAX_LENGTH = 3000

LOCATIONS_MODE_LABELS: dict[str, str] = {
    LOCATIONS_MODE_AUTO: "خودکار (نودهای پنل)",
    LOCATIONS_MODE_MANUAL: "دستی (متن خودم)",
    LOCATIONS_MODE_HIDDEN: "مخفی",
}


@dataclass(frozen=True)
class LocationsBlock:
    text: str
    custom: bool = False


def panel_locations_mode(panel) -> str:
    mode = str(subscription_settings(panel).get("locations_mode") or LOCATIONS_MODE_AUTO)
    return mode if mode in LOCATIONS_MODES else LOCATIONS_MODE_AUTO


def plain_location(text: str) -> str:
    """Text as a reader sees it: premium-emoji and other markdown stripped."""
    try:
        plain, _entities = Kenzo.parse_mode.parse(text)
    except Exception:
        return text
    return plain.strip()


def validate_locations_text(text: str) -> str | None:
    """Return why ``text`` cannot be saved as a panel's locations, or None when it is fine."""
    if not text.strip():
        return "متن خالی است."
    if len(text) > LOCATIONS_TEXT_MAX_LENGTH:
        return f"متن طولانی است (حداکثر {LOCATIONS_TEXT_MAX_LENGTH} کاراکتر)."
    return None


async def get_manual_locations_text(panel) -> str:
    """The stored text exactly as the admin wrote it; panels saved before the move fall back to their own field."""
    text = await BotTextCRUD().get_text(key=panel_locations_text_key(panel.code), lang=LOCATIONS_TEXT_LANG)
    if text is not None:
        return text
    return "\n".join(parse_locations_value(subscription_settings(panel).get("locations")))


async def save_manual_locations_text(panel_code: int, text: str) -> bool:
    """Store the text as sent (an empty text clears it). Callers validate first."""
    key = panel_locations_text_key(panel_code)
    if not text.strip():
        await BotTextCRUD().delete_text(key=key, lang=LOCATIONS_TEXT_LANG)
        return True
    return await BotTextCRUD().set_text(key=key, value=text.strip(), lang=LOCATIONS_TEXT_LANG)


# Statuses on the lightweight node list that mean "try the full list instead":
# 403 for a role granted ``nodes.read`` but not ``nodes.read_simple``, 404 for a
# panel too old to have the endpoint.
_SIMPLE_LIST_FALLBACK_STATUSES = frozenset({403, 404})


async def _list_panel_nodes(panel) -> list:
    """The panel's nodes (anything with a ``name``), all statuses, as the full list returned them.

    Prefers ``GET /api/nodes/simple`` (id, name, status only); the full
    ``GET /api/nodes`` also returns each node's API key and certificate, which the
    bot never needs.
    """
    api = PasarguardAPI(base_url=panel.base_url)
    try:
        return (await api.get_nodes_simple(token=panel.cookie, all=True)).nodes
    except httpx.HTTPStatusError as e:
        if e.response.status_code not in _SIMPLE_LIST_FALLBACK_STATUSES:
            raise
    return (await api.get_nodes(token=panel.cookie)).nodes


async def fetch_node_locations(panel, plan) -> list[str]:
    """Display names of the panel's nodes that serve this plan; raises if the panel cannot be reached."""
    filtered_nodes = filter_nodes_by_plan_type(await _list_panel_nodes(panel), plan, panel)
    return [format_node_name_for_display(node.name, panel) for node in filtered_nodes if getattr(node, "name", None)]


async def _auto_locations(panel, plan) -> LocationsBlock | None:
    """Node names for the invoice, or ``None`` (hide) when the panel login may not list nodes."""
    try:
        names = await fetch_node_locations(panel, plan)
    except httpx.HTTPStatusError as e:
        if e.response.status_code != 403:
            raise
        logger.warning(
            "Panel %s (%s): the bot's panel admin may not list nodes, so invoice locations are hidden. "
            "Grant its role nodes.read_simple in PasarGuard, or set this panel's invoice locations to manual.",
            getattr(panel, "code", "?"),
            getattr(panel, "name", "?"),
        )
        return None
    return LocationsBlock(LOCATIONS_SEPARATOR.join(names))


async def resolve_plan_locations(panel, plan) -> LocationsBlock | None:
    """The locations for ``plan`` on ``panel``; ``None`` means hide the section.

    Only the node path talks to the panel, so it is the only one that can raise;
    a login without permission to list nodes hides the section instead.
    """
    mode = panel_locations_mode(panel)
    if mode == LOCATIONS_MODE_HIDDEN:
        return None
    if mode == LOCATIONS_MODE_MANUAL:
        manual = (await get_manual_locations_text(panel)).strip()
        if manual:
            return LocationsBlock(manual, custom=True)
    return await _auto_locations(panel, plan)


def location_lines(block: LocationsBlock | None) -> list[str]:
    """Plain, non-empty lines of a locations block, for places that cannot render markdown."""
    if block is None:
        return []
    return [line.strip() for line in plain_location(block.text).split("\n") if line.strip()]


def replace_locations_section(template: str, replacement: str | None) -> str:
    """Swap the template's locations section — the ``{locations}`` line and the
    label line right above it — for ``replacement``, or drop it when ``None``."""
    kept: list[str] = []
    for line in template.split("\n"):
        if LOCATIONS_PLACEHOLDER in line:
            if kept and "لوکیشن" in kept[-1] and "{" not in kept[-1]:
                kept.pop()
            if replacement is not None:
                kept.append(replacement)
            continue
        kept.append(line)
    return "\n".join(kept)


def fill_locations(template: str, block: LocationsBlock | None, *, empty: str = " ") -> str:
    """Put the locations into an invoice template.

    Hidden removes the section; an admin-written text replaces the whole section
    (it carries its own label and layout); node names only fill ``{locations}``.
    """
    if block is None:
        return replace_locations_section(template, None)
    if block.custom:
        return replace_locations_section(template, block.text)
    return template.replace(LOCATIONS_PLACEHOLDER, block.text or empty)
