"""Central job registration — single source of truth for all scheduled jobs."""

from datetime import datetime, timedelta

from app.jobs.audit import purge_old_audit_logs
from app.jobs.backup import bootstrap_backup_job, register_backup_job_placeholder
from app.jobs.memory import memory_housekeeping
from app.jobs.panels.cleanup import get_cookies
from app.jobs.payments.transactions import (
    auto_confirm_job,
    expire_auto_card_invoices,
    expire_star_transactions,
    ir_gateways_checking,
    pol_checking,
    ton_checking,
    tonpays_checking,
    trx_checking,
    usdt_checking,
    usdt_networks_checking,
)
from app.jobs.prices import get_prices_and_update
from app.jobs.reseller.billing import run_reseller_billing
from app.jobs.reseller.bot_billing import run_bot_reseller_billing
from app.jobs.reseller.bot_renewal_alert import run_bot_reseller_renewal_alert
from app.jobs.reseller.expiry_reminder import run_reseller_expiry_reminder
from app.jobs.reseller.low_balance_warning import run_reseller_low_balance_warning
from app.jobs.scheduler import scheduler
from app.jobs.services.expiration import handle_service_expiration
from app.jobs.services.low_volume import check_low_volume
from app.logger import LogTag, get_logger

logger = get_logger(__name__)

_JOBS_REGISTERED = False
_JOB_STAGGER_SECONDS = 5
_JOB_JITTER_SECONDS = 10
_JOB_MISFIRE_GRACE_SECONDS = 30


def register_all_jobs() -> None:
    global _JOBS_REGISTERED
    if _JOBS_REGISTERED:
        return

    now = datetime.now()
    job_defs = [
        (handle_service_expiration, "interval", {"seconds": 60}, "service_expiration_handler"),
        (check_low_volume, "interval", {"seconds": 60}, "check_low_volume"),
        (get_cookies, "interval", {"minutes": 5}, "get_cookies"),
        (get_prices_and_update, "interval", {"minutes": 10}, "get_prices_and_update"),
        (auto_confirm_job, "interval", {"seconds": 60}, "auto_confirm_job"),
        (trx_checking, "interval", {"seconds": 60}, "trx_checking"),
        (usdt_checking, "interval", {"seconds": 60}, "usdt_checking"),
        (ton_checking, "interval", {"seconds": 60}, "ton_checking"),
        (usdt_networks_checking, "interval", {"seconds": 60}, "usdt_networks_checking"),
        (pol_checking, "interval", {"seconds": 60}, "pol_checking"),
        (tonpays_checking, "interval", {"seconds": 60}, "tonpays_checking"),
        (ir_gateways_checking, "interval", {"seconds": 60}, "ir_gateways_checking"),
        (expire_star_transactions, "interval", {"seconds": 60}, "expire_star_transactions"),
        (expire_auto_card_invoices, "interval", {"minutes": 1}, "expire_auto_card_invoices"),
        (run_reseller_billing, "interval", {"seconds": 60}, "reseller_billing"),
        (run_bot_reseller_billing, "interval", {"seconds": 60}, "bot_reseller_billing"),
        (run_bot_reseller_renewal_alert, "interval", {"minutes": 10}, "bot_reseller_renewal_alert"),
        (run_reseller_low_balance_warning, "interval", {"minutes": 5}, "reseller_low_balance_warning"),
        (run_reseller_expiry_reminder, "interval", {"minutes": 10}, "reseller_expiry_reminder"),
        (memory_housekeeping, "interval", {"minutes": 5}, "memory_housekeeping"),
        (purge_old_audit_logs, "interval", {"hours": 6}, "purge_old_audit_logs"),
    ]

    for i, (func, trigger, trigger_args, job_id) in enumerate(job_defs):
        scheduler.add_job(
            func,
            trigger,
            id=job_id,
            replace_existing=True,
            next_run_time=now + timedelta(seconds=_JOB_STAGGER_SECONDS * i),
            coalesce=True,
            max_instances=1,
            misfire_grace_time=_JOB_MISFIRE_GRACE_SECONDS,
            jitter=_JOB_JITTER_SECONDS,
            **trigger_args,
        )

    register_backup_job_placeholder()
    scheduler.add_job(
        bootstrap_backup_job,
        "date",
        run_date=now + timedelta(seconds=_JOB_STAGGER_SECONDS * len(job_defs)),
        id="backup_bootstrap",
        replace_existing=True,
        coalesce=True,
        max_instances=1,
        misfire_grace_time=_JOB_MISFIRE_GRACE_SECONDS,
    )

    _JOBS_REGISTERED = True
    logger.debug("%s Registered %s scheduled jobs (+ backup)", LogTag.SCHEDULER, len(job_defs))
