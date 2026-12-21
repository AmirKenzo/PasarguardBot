"""Wallet history: the user's wallet ledger, newest first."""

from fastapi import APIRouter

from app.db.crud.wallet_ledger import list_for_user
from app.models.webapp.wallet_history import (
    WebAppWalletEntry,
    WebAppWalletHistoryRequest,
    WebAppWalletHistoryResponse,
)
from app.routers.webapp.auth import authenticate_user
from app.routers.webapp.errors import internal_error

router = APIRouter()


@router.post("/webapp/wallet/history", response_model=WebAppWalletHistoryResponse)
async def get_webapp_wallet_history(request: WebAppWalletHistoryRequest) -> WebAppWalletHistoryResponse:
    """Every change to the user's wallet balance (top-ups, purchases, renewals, refunds, admin changes)."""
    try:
        user_id = await authenticate_user(init_data=request.init_data, session_token=request.session_token)
        rows, total = await list_for_user(user_id, page=request.page, limit=request.limit)
        return WebAppWalletHistoryResponse(
            ok=True,
            entries=[
                WebAppWalletEntry(
                    id=row.id,
                    delta=int(row.delta),
                    balance_after=row.balance_after,
                    reason=row.reason,
                    ref_type=row.ref_type,
                    ref_id=row.ref_id,
                    created_at=int(row.created_at),
                )
                for row in rows
            ],
            total=total,
            page=request.page,
            limit=request.limit,
            total_pages=(total + request.limit - 1) // request.limit,
        )
    except ValueError as e:
        return WebAppWalletHistoryResponse(ok=False, error=str(e))
    except Exception:
        return WebAppWalletHistoryResponse(ok=False, error=internal_error("get_webapp_wallet_history"))
