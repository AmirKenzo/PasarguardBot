import { useState } from "react";
import { AlertTriangle, Check, RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button, ErrorState } from "../../../components/ui";
import { panelPanelsApi } from "../../../api/panel";
import { usePanelAction, usePanelQuery } from "../../../queries/usePanelApi";

export function ConfigImportTab({ code, panelType }: { code: number; panelType?: string }) {
  const { t } = useTranslation();
  const [page, setPage] = useState(0);
  const query = usePanelQuery(["panel-config-import", code, page], (auth) =>
    panelPanelsApi.getConfigImport({ code, page, ...auth })
  );
  const invalidate = [["panel-config-import", code]];
  const approve = usePanelAction(panelPanelsApi.approveConfigImport, { invalidate });
  const stop = usePanelAction(panelPanelsApi.stopConfigImport, { invalidate });
  const data = query.data;
  const busy = query.isFetching || approve.isPending || stop.isPending;

  if (query.isError && !data) {
    return <ErrorState message={query.error.message} onRetry={() => void query.refetch()} />;
  }
  if (!data) return <p className="text-xs text-muted">{t("panel.panels.configImport.loading")}</p>;

  const counts: [string, number][] = [
    [t("panel.panels.configImport.total"), data.total],
    [t("panel.panels.configImport.inBot"), data.in_bot],
    [t("panel.panels.configImport.new"), data.new],
    [t("panel.panels.configImport.waiting"), data.waiting],
    [t("panel.panels.configImport.withoutId"), data.without_id],
    [t("panel.panels.configImport.expired"), data.expired],
  ];
  const problems: [string, string[]][] = [
    [t("panel.panels.configImport.badId"), data.bad_id],
    [t("panel.panels.configImport.otherOwner"), data.other_owner],
  ];

  return (
    <div className="space-y-4">
      <p className="text-xs leading-relaxed text-muted">{t(panelType === "xui" ? "panel.panels.configImport.hintXui" : "panel.panels.configImport.hint")}</p>
      <p className="text-xs font-semibold">
        {data.enabled ? t("panel.panels.configImport.on") : t("panel.panels.configImport.off")}
      </p>
      <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
        {counts.map(([label, count]) => (
          <div key={label} className="rounded-md border border-border/60 p-2">
            <p className="text-2xs text-muted">{label}</p>
            <p className="text-sm font-semibold">{count}</p>
          </div>
        ))}
      </div>
      {problems
        .filter(([, names]) => names.length > 0)
        .map(([label, names]) => (
          <div key={label} className="flex items-start gap-2 rounded-md border border-warning/30 bg-warning/10 p-3">
            <AlertTriangle size={15} className="mt-0.5 shrink-0 text-warning" />
            <p className="break-words text-xs leading-relaxed text-warning">
              {label}: <span dir="ltr">{names.slice(0, 10).join(", ")}</span>
              {names.length > 10 ? ` … (${names.length})` : ""}
            </p>
          </div>
        ))}
      {data.rows.length > 0 && (
        <div className="divide-y divide-border/60 rounded-md border border-border/60">
          {data.rows.map((row) => (
            <div key={row.username} className="flex items-center justify-between gap-3 p-2 text-xs">
              <span className="min-w-0 truncate font-semibold" dir="ltr">
                {row.username}
              </span>
              <span className="shrink-0 text-end text-muted">
                <span dir="ltr">{row.telegram_id}</span>
                {" · "}
                {row.name || (row.started ? t("panel.panels.configImport.started") : t("panel.panels.configImport.notStarted"))}
                {row.approved ? ` · ${t("panel.panels.configImport.approved")}` : ""}
              </span>
            </div>
          ))}
        </div>
      )}
      {data.pages > 1 && (
        <div className="flex items-center justify-center gap-3 text-xs">
          <Button variant="ghost" size="sm" disabled={busy || data.page === 0} onClick={() => setPage(data.page - 1)}>
            {t("panel.panels.configImport.previous")}
          </Button>
          <span>
            {data.page + 1} / {data.pages}
          </span>
          <Button
            variant="ghost"
            size="sm"
            disabled={busy || data.page + 1 >= data.pages}
            onClick={() => setPage(data.page + 1)}
          >
            {t("panel.panels.configImport.next")}
          </Button>
        </div>
      )}
      <div className="flex flex-wrap gap-2">
        {(data.new > 0 || !data.enabled) && (
          <Button size="sm" disabled={busy} onClick={() => approve.mutate({ code, last_id: data.last_id })}>
            <Check size={14} />
            {data.new > 0
              ? t("panel.panels.configImport.approve", { count: data.new })
              : t("panel.panels.configImport.start")}
          </Button>
        )}
        <Button variant="secondary" size="sm" disabled={busy} onClick={() => void query.refetch()}>
          <RefreshCw size={14} />
          {t("panel.panels.configImport.refresh")}
        </Button>
        {data.enabled && (
          <Button variant="danger" size="sm" disabled={busy} onClick={() => stop.mutate({ code })}>
            {t("panel.panels.configImport.stop")}
          </Button>
        )}
      </div>
    </div>
  );
}
