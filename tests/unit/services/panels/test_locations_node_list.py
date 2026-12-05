"""Auto invoice locations read the lightweight node list and never invent countries."""

from __future__ import annotations

import asyncio
from pathlib import Path
from types import SimpleNamespace

import httpx
import pytest

from app.services.panels import locations as locations_module
from app.services.panels.locations import LocationsBlock, resolve_plan_locations
from app.telegram.user.shop import helpers

PLAN = SimpleNamespace(plan_type="volume", data_limit_reset_strategy="no_reset")
OLD_FALLBACK_FLAGS = "🇺🇸 🇹🇷 🇫🇮 🇩🇪 🇦🇲"


def _panel(**subscription) -> SimpleNamespace:
    return SimpleNamespace(
        code=7, name="Panel 7", base_url="https://panel.example", cookie="c", subscription_settings=subscription
    )


def _status_error(code: int, path: str) -> httpx.HTTPStatusError:
    request = httpx.Request("GET", f"https://panel.example{path}")
    return httpx.HTTPStatusError("err", request=request, response=httpx.Response(code, request=request))


def _nodes(*names: str) -> SimpleNamespace:
    return SimpleNamespace(nodes=[SimpleNamespace(id=i, name=name) for i, name in enumerate(names, 1)])


@pytest.fixture
def api(monkeypatch: pytest.MonkeyPatch) -> SimpleNamespace:
    """A fake PasarGuard client; set ``simple``/``full`` to a response or an exception."""
    state = SimpleNamespace(simple=_nodes("node-a", "node-b"), full=_nodes("full-a"), calls=[])

    def answer(value):
        if isinstance(value, Exception):
            raise value
        return value

    class FakeAPI:
        def __init__(self, base_url: str) -> None:
            pass

        async def get_nodes_simple(self, *, token: str, all: bool = False):
            state.calls.append(("simple", all))
            return answer(state.simple)

        async def get_nodes(self, *, token: str):
            state.calls.append(("full", None))
            return answer(state.full)

    monkeypatch.setattr(locations_module, "PasarguardAPI", FakeAPI)
    return state


def test_auto_uses_the_simple_node_list(api: SimpleNamespace) -> None:
    block = asyncio.run(resolve_plan_locations(_panel(), PLAN))
    assert block == LocationsBlock("node-a ⌁ node-b")
    assert api.calls == [("simple", True)]


def test_simple_list_still_filters_by_plan_prefix(api: SimpleNamespace) -> None:
    api.simple = _nodes("LT - Germany", "UL - Finland", "HYB - Netherlands")
    panel = _panel(node_prefixes=["LT -", "UL -", "HYB -"])
    assert asyncio.run(resolve_plan_locations(panel, PLAN)) == LocationsBlock("LT - Germany ⌁ HYB - Netherlands")


@pytest.mark.parametrize("status", [403, 404])
def test_falls_back_to_the_full_list_when_simple_is_unavailable(api: SimpleNamespace, status: int) -> None:
    api.simple = _status_error(status, "/api/nodes/simple")
    assert asyncio.run(resolve_plan_locations(_panel(), PLAN)) == LocationsBlock("full-a")
    assert api.calls == [("simple", True), ("full", None)]


def test_login_that_cannot_list_nodes_hides_the_section(api: SimpleNamespace) -> None:
    api.simple = _status_error(403, "/api/nodes/simple")
    api.full = _status_error(403, "/api/nodes")
    assert asyncio.run(resolve_plan_locations(_panel(), PLAN)) is None
    assert asyncio.run(helpers._buy_plan_locations(_panel(), PLAN)) is None


def test_manual_without_text_hides_when_nodes_are_forbidden(
    api: SimpleNamespace, monkeypatch: pytest.MonkeyPatch
) -> None:
    async def no_text(self, key: str, lang: str | None = None) -> None:
        return None

    monkeypatch.setattr(locations_module.BotTextCRUD, "get_text", no_text)
    api.simple = _status_error(403, "/api/nodes/simple")
    api.full = _status_error(403, "/api/nodes")
    assert asyncio.run(resolve_plan_locations(_panel(locations_mode="manual"), PLAN)) is None


def test_other_panel_errors_still_show_the_retry_message(api: SimpleNamespace) -> None:
    api.simple = _status_error(500, "/api/nodes/simple")
    block = asyncio.run(helpers._buy_plan_locations(_panel(), PLAN))
    assert block is not None and block.text.startswith("❌")
    assert api.calls == [("simple", True)]


def test_no_hard_coded_fallback_flags_in_the_app() -> None:
    app_dir = Path(locations_module.__file__).resolve().parents[2]
    offenders = [str(path) for path in app_dir.rglob("*.py") if OLD_FALLBACK_FLAGS in path.read_text(encoding="utf-8")]
    assert offenders == []
