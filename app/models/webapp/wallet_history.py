"""WebApp DTOs: wallet ledger history (every balance change and why)."""

from pydantic import BaseModel, Field


class WebAppWalletEntry(BaseModel):
    id: int
    delta: int = Field(description="Signed toman: positive added to the wallet, negative taken from it")
    balance_after: int | None = None
    reason: str = Field(description="topup_card, purchase, renew, extra_volume, refund, admin_adjust, ...")
    ref_type: str | None = None
    ref_id: str | None = None
    created_at: int


class WebAppWalletHistoryRequest(BaseModel):
    session_token: str | None = Field(None, description="Session token from login")
    init_data: str | None = Field(None, description="Telegram init data")
    page: int = Field(1, ge=1)
    limit: int = Field(20, ge=1, le=50)


class WebAppWalletHistoryResponse(BaseModel):
    ok: bool
    entries: list[WebAppWalletEntry] = Field(default_factory=list)
    total: int = 0
    page: int = 1
    limit: int = 20
    total_pages: int = 0
    error: str | None = None
