import { useState } from "react";
import { keepPreviousData } from "@tanstack/react-query";
import {
  ArrowLeft,
  Bot,
  CircleHelp,
  Clock,
  CreditCard,
  Database,
  Gamepad2,
  Gift,
  RefreshCw,
  ShoppingCart,
  Undo2,
  UserCog,
  Users,
  type LucideIcon,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { panelUsersApi } from "../../api/panel";
import { ChipTabs, ErrorState, IconBadge, Pagination, Skeleton } from "../../components/ui";
import { formatNumber, formatUnixDate } from "../../lib/format";
import { usePanelQuery } from "../../queries/usePanelApi";
import type { PanelUserWalletEntryRow, WalletHistoryKind } from "../../types/panel";
import { SectionCard } from "./components";

const KINDS: WalletHistoryKind[] = ["all", "in", "out", "admin"];

const REASON_ICONS: Record<string, LucideIcon> = {
  topup_card: CreditCard,
  topup_crypto: CreditCard,
  topup_gateway: CreditCard,
  topup_tonpays: CreditCard,
  topup_stars: CreditCard,
  purchase: ShoppingCart,
  renew: RefreshCw,
  extra_volume: Database,
  extra_time: Clock,
  reseller_purchase: Bot,
  reseller_addon: Bot,
  reseller_billing: Bot,
  reseller_renew: Bot,
  refund: Undo2,
  referral: Users,
  gift_code: Gift,
  game_prize: Gamepad2,
  admin_adjust: UserCog,
  admin_bulk: UserCog,
};

const REF_LABELS: Record<string, string> = {
  service: "service",
  reseller_account: "reseller",
  reseller_admin: "reseller",
  bot_reseller: "reseller",
  referred_user: "user",
  referrer: "user",
};

function refLabel(entry: PanelUserWalletEntryRow, t: TFunction): string | null {
  if (entry.actor_id != null) return t("panel.userDetail.walletHistory.refs.admin", { id: entry.actor_id });
  if (!entry.ref_id) return null;
  const label = REF_LABELS[entry.ref_type || ""] || "payment";
  return t(`panel.userDetail.walletHistory.refs.${label}`, { id: entry.ref_id });
}

export function WalletHistorySection({ userId }: { userId: number }) {
  const { t } = useTranslation();
  const [kind, setKind] = useState<WalletHistoryKind>("all");
  const [page, setPage] = useState(1);

  const query = usePanelQuery(
    ["user", userId, "wallet-history", kind, page],
    (auth) => panelUsersApi.walletHistory({ ...auth, user_id: userId, kind, page, limit: 10 }),
    { placeholderData: keepPreviousData }
  );
  const entries = query.data?.entries || [];

  return (
    <SectionCard
      title={t("panel.userDetail.walletHistory.title")}
      description={t("panel.userDetail.walletHistory.description")}
    >
      <ChipTabs
        className="mb-3"
        options={KINDS.map((value) => ({ value, label: t(`panel.userDetail.walletHistory.kinds.${value}`) }))}
        value={kind}
        onChange={(value) => {
          setKind(value);
          setPage(1);
        }}
      />

      {query.isError ? (
        <ErrorState message={query.error.message} onRetry={() => void query.refetch()} />
      ) : query.isPending ? (
        <div className="space-y-2">
          {Array.from({ length: 4 }).map((_, i) => (
            <Skeleton key={i} className="h-12 w-full rounded-md" />
          ))}
        </div>
      ) : entries.length ? (
        <div
          className={`divide-y divide-border/60 transition-opacity ${query.isPlaceholderData ? "opacity-60" : ""}`}
          aria-busy={query.isPlaceholderData || undefined}
        >
          {entries.map((entry) => (
            <WalletEntry key={entry.id} entry={entry} />
          ))}
        </div>
      ) : (
        <p className="py-6 text-center text-sm text-muted">
          {t(kind === "all" ? "panel.userDetail.walletHistory.empty" : "panel.userDetail.walletHistory.emptyFilter")}
        </p>
      )}

      {(query.data?.meta.total_pages || 0) > 1 && (
        <div className="mt-4">
          <Pagination page={page} totalPages={query.data?.meta.total_pages || 1} onChange={setPage} />
        </div>
      )}
    </SectionCard>
  );
}

function WalletEntry({ entry }: { entry: PanelUserWalletEntryRow }) {
  const { t } = useTranslation();
  const added = entry.delta > 0;
  const byAdmin = entry.reason.startsWith("admin_");
  const ref = refLabel(entry, t);

  return (
    <div className="flex items-center gap-2.5 py-2.5 first:pt-0 last:pb-0">
      <IconBadge
        icon={REASON_ICONS[entry.reason] || CircleHelp}
        tone={byAdmin ? "warning" : added ? "success" : "muted"}
        size="sm"
      />
      <div className="min-w-0 flex-1">
        <div className="text-xs font-semibold text-text">
          {t(`panel.userDetail.walletHistory.reasons.${entry.reason}`, { defaultValue: entry.reason })}
        </div>
        <div className="break-words text-2xs text-muted">
          {ref && (
            <>
              <bdi>{ref}</bdi>
              {" · "}
            </>
          )}
          <bdi>{formatUnixDate(entry.created_at)}</bdi>
        </div>
      </div>
      <div className="shrink-0 text-end">
        <div className={`text-xs font-semibold ${added ? "text-success" : "text-danger"}`}>
          <span dir="ltr">
            {added ? "+" : "−"}
            {formatNumber(Math.abs(entry.delta))}
          </span>{" "}
          <span className="text-2xs font-normal">{t("common.toman")}</span>
        </div>
        {entry.balance_before != null && entry.balance_after != null && (
          <div
            className="flex items-center justify-end gap-1 text-2xs text-muted"
            title={t("panel.userDetail.walletHistory.balanceChange", {
              before: formatNumber(entry.balance_before),
              after: formatNumber(entry.balance_after),
            })}
          >
            <span dir="ltr">{formatNumber(entry.balance_before)}</span>
            <ArrowLeft size={11} className="ltr:rotate-180" />
            <span dir="ltr" className="text-text">
              {formatNumber(entry.balance_after)}
            </span>
          </div>
        )}
      </div>
    </div>
  );
}
