import { useEffect, useState } from "react";
import type { ReactNode } from "react";
import type { LucideIcon } from "lucide-react";
import {
  AlertTriangle,
  Building2,
  Check,
  Clock,
  Copy,
  Database,
  Gift,
  LayoutGrid,
  Link2,
  PackagePlus,
  Palette,
  Plus,
  RefreshCw,
  Sparkles,
  Trash2,
  Users,
  X as XIcon,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { Button, ErrorState, Input } from "../../../components/ui";
import { SegmentedControl } from "../../../components/ui/Select";
import { FormModal, Toggle } from "../components";
import { panelPanelsApi } from "../../../api/panel";
import type {
  PanelButtonSettings,
  PanelButtonStyleResponse,
  PanelResellerButtonSettings,
  PanelDetailSettingsResponse,
  PanelDetailSettingsSaveRequest,
  PanelSubscriptionSettings,
  PanelTimeUpgradePlan,
  PanelTypeOption,
  PanelVolumeUpgradePlan,
} from "../../../types/panel";
import { usePanelAction, usePanelQuery } from "../../../queries/usePanelApi";
import { copyToClipboard } from "../../../lib/format";
import { useToast } from "../../../components/ui/Toast";
import { ConfigImportTab } from "./ConfigImportTab";
import { STYLE_CLASSES, SWATCH_CLASSES } from "../keyboard/shared";

type TabKey = "style" | "buttons" | "subscription" | "trial" | "renewal" | "addons" | "features" | "reseller" | "configImport";

function buttonDefs(t: TFunction): { key: keyof PanelButtonSettings; label: string; desc: string }[] {
  return [
    { key: "time", label: t("panel.panels.btn.time"), desc: t("panel.panels.btnDesc.time") },
    { key: "volume", label: t("panel.panels.btn.volume"), desc: t("panel.panels.btnDesc.volume") },
    { key: "renew", label: t("panel.panels.btn.renew"), desc: t("panel.panels.btnDesc.renew") },
    { key: "change_subscription", label: t("panel.panels.btn.changeSub"), desc: t("panel.panels.btnDesc.changeSub") },
    { key: "other_links", label: t("panel.panels.btn.otherLinks"), desc: t("panel.panels.btnDesc.otherLinks") },
    { key: "change_link", label: t("panel.panels.btn.changeLink"), desc: t("panel.panels.btnDesc.changeLink") },
    { key: "copy_link", label: t("panel.panels.btn.copyLink"), desc: t("panel.panels.btnDesc.copyLink") },
    { key: "qr", label: t("panel.panels.btn.qr"), desc: t("panel.panels.btnDesc.qr") },
    { key: "transfer", label: t("panel.panels.btn.transfer"), desc: t("panel.panels.btnDesc.transfer") },
    { key: "clients", label: t("panel.panels.btn.clients"), desc: t("panel.panels.btnDesc.clients") },
    { key: "usage_chart", label: t("panel.panels.btn.usageChart"), desc: t("panel.panels.btnDesc.usageChart") },
    { key: "info", label: t("panel.panels.btn.info"), desc: t("panel.panels.btnDesc.info") },
    { key: "delete_service", label: t("panel.panels.btn.deleteService"), desc: t("panel.panels.btnDesc.deleteService") },
  ];
}

function resellerButtonDefs(t: TFunction): { key: keyof PanelResellerButtonSettings; label: string; desc: string }[] {
  return [
    { key: "credentials", label: t("panel.panels.rsBtn.credentials"), desc: t("panel.panels.rsBtnDesc.credentials") },
    { key: "change_password", label: t("panel.panels.rsBtn.changePassword"), desc: t("panel.panels.rsBtnDesc.changePassword") },
    { key: "toggle_status", label: t("panel.panels.rsBtn.toggleStatus"), desc: t("panel.panels.rsBtnDesc.toggleStatus") },
    { key: "usage_report", label: t("panel.panels.rsBtn.usageReport"), desc: t("panel.panels.rsBtnDesc.usageReport") },
    { key: "usage_cap", label: t("panel.panels.rsBtn.usageCap"), desc: t("panel.panels.rsBtnDesc.usageCap") },
    { key: "buy_user_capacity", label: t("panel.panels.rsBtn.buyCapacity"), desc: t("panel.panels.rsBtnDesc.buyCapacity") },
    { key: "extra_days", label: t("panel.panels.rsBtn.extraDays"), desc: t("panel.panels.rsBtnDesc.extraDays") },
    { key: "extra_volume", label: t("panel.panels.rsBtn.extraVolume"), desc: t("panel.panels.rsBtnDesc.extraVolume") },
    { key: "delete", label: t("panel.panels.rsBtn.delete"), desc: t("panel.panels.rsBtnDesc.delete") },
  ];
}

function FieldLabel({ children }: { children: ReactNode }) {
  return <span className="mb-1.5 block text-sm text-muted">{children}</span>;
}

function Hint({ children }: { children: ReactNode }) {
  return <p className="mt-1.5 text-xs leading-relaxed text-muted">{children}</p>;
}

/** Editable add-on plan row; values stay strings so partial input like "2." is not lost. */
interface PlanRow {
  key: string;
  id: number | null;
  value: string;
  price: string;
}

let planRowSeq = 0;
const newRowKey = () => `plan-row-${++planRowSeq}`;

function volumeRows(plans: PanelVolumeUpgradePlan[]): PlanRow[] {
  return plans.map((p) => ({ key: newRowKey(), id: p.id, value: String(p.storage_gb), price: String(p.price) }));
}

function timeRows(plans: PanelTimeUpgradePlan[]): PlanRow[] {
  return plans.map((p) => ({ key: newRowKey(), id: p.id, value: String(p.duration_days), price: String(p.price) }));
}

function planValueValid(row: PlanRow, integer: boolean): boolean {
  const value = Number(row.value);
  return row.value.trim() !== "" && Number.isFinite(value) && value > 0 && (!integer || Number.isInteger(value));
}

function planPriceValid(row: PlanRow): boolean {
  return /^\d+$/.test(row.price.trim());
}

function planRowsValid(rows: PlanRow[], integer: boolean): boolean {
  return rows.every((row) => planValueValid(row, integer) && planPriceValid(row));
}

interface PlanListEditorProps {
  title: string;
  hint: string;
  icon: LucideIcon;
  valueLabel: string;
  addLabel: string;
  integer: boolean;
  rows: PlanRow[];
  showErrors: boolean;
  onChange: (rows: PlanRow[]) => void;
}

function PlanListEditor({
  title,
  hint,
  icon: Icon,
  valueLabel,
  addLabel,
  integer,
  rows,
  showErrors,
  onChange,
}: PlanListEditorProps) {
  const { t } = useTranslation();
  const update = (key: string, patch: Partial<PlanRow>) =>
    onChange(rows.map((row) => (row.key === key ? { ...row, ...patch } : row)));

  return (
    <div className="rounded-md border border-border p-3">
      <div className="mb-3 flex items-start justify-between gap-2">
        <div>
          <p className="flex items-center gap-1.5 text-sm font-semibold">
            <Icon size={15} className="text-primary" />
            {title}
          </p>
          <Hint>{hint}</Hint>
        </div>
        <span className="shrink-0 rounded-md bg-primary/12 px-2 py-0.5 text-xs font-medium text-primary">
          {t("panel.panels.planCount", { count: rows.length })}
        </span>
      </div>
      {rows.length === 0 ? (
        <p className="mb-3 rounded-md border border-dashed border-border p-3 text-center text-xs text-muted">
          {t("panel.panels.noPlans")}
        </p>
      ) : (
        <div className="mb-3 space-y-2">
          {rows.map((row) => (
            <div key={row.key} className="flex items-start gap-2">
              <div className="grid flex-1 grid-cols-2 gap-2">
                <Input
                  dense
                  label={valueLabel}
                  inputMode={integer ? "numeric" : "decimal"}
                  value={row.value}
                  error={showErrors && !planValueValid(row, integer) ? t("panel.panels.planValueInvalid") : null}
                  onChange={(e) =>
                    update(row.key, { value: e.target.value.replace(integer ? /\D/g : /[^\d.]/g, "") })
                  }
                />
                <Input
                  dense
                  label={t("panel.panels.planPrice")}
                  inputMode="numeric"
                  value={row.price}
                  error={showErrors && !planPriceValid(row) ? t("panel.panels.planPriceInvalid") : null}
                  onChange={(e) => update(row.key, { price: e.target.value.replace(/\D/g, "") })}
                />
              </div>
              <button
                type="button"
                aria-label={t("panel.panels.removePlan")}
                title={t("panel.panels.removePlan")}
                className="mt-6 rounded-md border border-border p-2 text-danger hover:bg-danger/10"
                onClick={() => onChange(rows.filter((r) => r.key !== row.key))}
              >
                <Trash2 size={14} />
              </button>
            </div>
          ))}
        </div>
      )}
      <Button
        size="sm"
        variant="secondary"
        fullWidth
        onClick={() => onChange([...rows, { key: newRowKey(), id: null, value: "", price: "" }])}
      >
        <Plus size={14} />
        {addLabel}
      </Button>
    </div>
  );
}

export interface PanelSettingsModalProps {
  code: number | null;
  name?: string;
  panelType?: PanelTypeOption;
  onClose: () => void;
}

export function PanelSettingsModal({ code, name, panelType, onClose }: PanelSettingsModalProps) {
  const { t } = useTranslation();
  const toast = useToast();
  const [activeTab, setActiveTab] = useState<TabKey>("style");
  const hasResellers = panelType?.resellers !== false;
  const [draft, setDraft] = useState<PanelDetailSettingsResponse | null>(null);
  const [styleDraft, setStyleDraft] = useState<PanelButtonStyleResponse | null>(null);
  const [originalIconId, setOriginalIconId] = useState<string | null | undefined>(null);
  const [newPrefixDraft, setNewPrefixDraft] = useState("");
  const [volumePlanRows, setVolumePlanRows] = useState<PlanRow[]>([]);
  const [timePlanRows, setTimePlanRows] = useState<PlanRow[]>([]);
  const [showPlanErrors, setShowPlanErrors] = useState(false);

  const settingsQuery = usePanelQuery(
    ["panel-settings", code],
    (auth) => panelPanelsApi.getPanelSettings({ code: code as number, ...auth }),
    { enabled: code !== null }
  );
  const styleQuery = usePanelQuery(
    ["panel-button-style", code],
    (auth) => panelPanelsApi.getPanelButtonStyle({ code: code as number, ...auth }),
    { enabled: code !== null }
  );
  const groupsQuery = usePanelQuery(
    ["panel-groups", code],
    (auth) => panelPanelsApi.getPanelGroups({ code: code as number, ...auth }),
    { enabled: code !== null }
  );

  useEffect(() => {
    if (settingsQuery.data) {
      setDraft(settingsQuery.data);
      setVolumePlanRows(volumeRows(settingsQuery.data.volume_plans ?? []));
      setTimePlanRows(timeRows(settingsQuery.data.time_plans ?? []));
      setShowPlanErrors(false);
    }
  }, [settingsQuery.data]);
  useEffect(() => {
    if (styleQuery.data) {
      setStyleDraft(styleQuery.data);
      setOriginalIconId(styleQuery.data.icon_id ?? null);
    }
  }, [styleQuery.data]);
  useEffect(() => {
    if (code === null) {
      setActiveTab("style");
      setDraft(null);
      setStyleDraft(null);
      setNewPrefixDraft("");
      setVolumePlanRows([]);
      setTimePlanRows([]);
      setShowPlanErrors(false);
    }
  }, [code]);

  const saveSettings = usePanelAction(panelPanelsApi.savePanelSettings, {
    invalidate: [["panels"], ["panel-settings", code]],
  });
  const saveStyle = usePanelAction(panelPanelsApi.savePanelButtonStyle, {
    invalidate: [["panel-button-style", code]],
  });

  const handleSave = () => {
    if (!draft || !code || saveSettings.isPending || saveStyle.isPending) return;
    if (!planRowsValid(volumePlanRows, false) || !planRowsValid(timePlanRows, true)) {
      setShowPlanErrors(true);
      setActiveTab("addons");
      return;
    }
    const payload: PanelDetailSettingsSaveRequest = {
      code,
      buttons: draft.buttons,
      subscription: draft.subscription,
      trial: draft.trial,
      renewal: draft.renewal,
      sales: draft.sales,
      custom_buy: draft.custom_buy,
      reseller_buttons: draft.reseller_buttons,
      volume_plans: volumePlanRows.map((row) => ({
        id: row.id,
        storage_gb: Number(row.value),
        price: Number(row.price),
      })),
      time_plans: timePlanRows.map((row) => ({
        id: row.id,
        duration_days: Number(row.value),
        price: Number(row.price),
      })),
    };
    const saves: Promise<unknown>[] = [saveSettings.mutateAsync(payload)];
    const styleChanged =
      styleDraft &&
      styleQuery.data &&
      (styleDraft.text !== styleQuery.data.text ||
        styleDraft.style !== styleQuery.data.style ||
        (styleDraft.icon_id ?? null) !== (styleQuery.data.icon_id ?? null));
    if (styleDraft && styleChanged) {
      const iconCleared = originalIconId != null && styleDraft.icon_id == null;
      saves.push(
        saveStyle.mutateAsync({
          code,
          text: styleDraft.text,
          style: styleDraft.style,
          icon_id: styleDraft.icon_id ?? undefined,
          clear_icon: iconCleared,
        })
      );
    }
    // Close only once every save succeeded; failures are toasted by usePanelAction and keep the modal open.
    Promise.all(saves).then(onClose, () => undefined);
  };

  const isLoading = settingsQuery.isLoading || styleQuery.isLoading;
  // A failed background refetch keeps the cached data usable; only a failed first load blocks the form.
  const loadError = (!settingsQuery.data && settingsQuery.error) || (!styleQuery.data && styleQuery.error) || null;

  const TABS: { key: TabKey; label: string; icon: LucideIcon }[] = [
    { key: "style", label: t("panel.panels.tab.style"), icon: Palette },
    { key: "buttons", label: t("panel.panels.tab.buttons"), icon: LayoutGrid },
    { key: "subscription", label: t("panel.panels.tab.subscription"), icon: Users },
    { key: "trial", label: t("panel.panels.tab.trial"), icon: Gift },
    { key: "renewal", label: t("panel.panels.tab.renewal"), icon: RefreshCw },
    { key: "addons", label: t("panel.panels.tab.addons"), icon: PackagePlus },
    { key: "features", label: t("panel.panels.tab.features"), icon: Sparkles },
    { key: "reseller", label: t("panel.panels.tab.reseller"), icon: Building2 },
    { key: "configImport", label: t("panel.panels.configImport.tab"), icon: Link2 },
  ];
  const hiddenTabs: TabKey[] = [];
  if (!hasResellers) hiddenTabs.push("reseller");
  if (!panelType?.config_import) hiddenTabs.push("configImport");
  const visibleTabs = TABS.filter((tab) => !hiddenTabs.includes(tab.key));

  return (
    <FormModal
      open={code !== null}
      onClose={onClose}
      title={name ? t("panel.panels.settingsTitle", { name }) : t("panel.panels.fullSettings")}
      size="xl"
    >
      {loadError ? (
        <ErrorState
          message={loadError.message}
          onRetry={() => {
            if (settingsQuery.isError) void settingsQuery.refetch();
            if (styleQuery.isError) void styleQuery.refetch();
          }}
        />
      ) : isLoading || !draft || !styleDraft ? (
        <div className="h-72 animate-pulse rounded-md bg-surface-2" />
      ) : (
        <div className="flex flex-col gap-4">
          <div className="flex flex-wrap gap-1.5 rounded-md bg-surface-2 p-1.5">
            {visibleTabs.map((tab) => {
              const Icon = tab.icon;
              const active = tab.key === activeTab;
              return (
                <button
                  key={tab.key}
                  onClick={() => setActiveTab(tab.key)}
                  className={`flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium transition-colors ${
                    active ? "bg-primary text-primary-text shadow-sm" : "text-muted hover:text-text"
                  }`}
                >
                  <Icon size={13} />
                  {tab.label}
                </button>
              );
            })}
          </div>

          <div className="max-h-[58vh] overflow-y-auto pe-1">
            {activeTab === "style" && (
              <div className="space-y-4">
                <p className="text-xs leading-relaxed text-muted">{t("panel.panels.styleTabHint")}</p>
                <div className="flex flex-col items-center gap-2 rounded-md border border-dashed border-border p-5">
                  <span className="text-xs text-muted">{t("panel.panels.stylePreview")}</span>
                  <span
                    className={`inline-flex items-center gap-1.5 rounded-md border px-4 py-2 text-sm font-semibold ${
                      STYLE_CLASSES[styleDraft.style] ?? STYLE_CLASSES[""]
                    }`}
                  >
                    {styleDraft.icon_id ? <span>✨</span> : null}
                    {styleDraft.text || name}
                  </span>
                </div>
                <div>
                  <Input
                    label={t("panel.panels.buttonText")}
                    value={styleDraft.text}
                    onChange={(e) => setStyleDraft({ ...styleDraft, text: e.target.value })}
                  />
                  <Hint>{t("panel.panels.buttonTextHint")}</Hint>
                </div>
                <div>
                  <FieldLabel>{t("panel.panels.buttonColor")}</FieldLabel>
                  <div className="flex flex-wrap gap-2">
                    {(["primary", "success", "danger", ""] as const).map((value) => (
                      <button
                        key={value || "none"}
                        onClick={() => setStyleDraft({ ...styleDraft, style: value })}
                        className={`flex items-center gap-1.5 rounded-md border px-3 py-1.5 text-xs font-medium transition-colors ${
                          styleDraft.style === value
                            ? "border-primary/40 bg-primary/12 text-primary"
                            : "border-border text-muted hover:text-text"
                        }`}
                      >
                        <span
                          className={`h-2 w-2 rounded-full ${value ? SWATCH_CLASSES[value] : "border-[1.5px] border-current"}`}
                        />
                        {value === "primary" && t("panel.panels.colorBlue")}
                        {value === "success" && t("panel.panels.colorGreen")}
                        {value === "danger" && t("panel.panels.colorRed")}
                        {value === "" && t("panel.panels.colorNone")}
                      </button>
                    ))}
                  </div>
                </div>
                <div>
                  <Input
                    label={t("panel.panels.premiumIcon")}
                    ltr
                    inputMode="numeric"
                    value={styleDraft.icon_id ?? ""}
                    onChange={(e) => {
                      const digits = e.target.value.replace(/\D/g, "");
                      setStyleDraft({ ...styleDraft, icon_id: digits || null });
                    }}
                  />
                  <Hint>{t("panel.panels.premiumIconHint")}</Hint>
                  <div className="mt-2 flex gap-2">
                    <button
                      className="rounded-md border border-border px-3 py-1.5 text-xs text-muted hover:bg-surface-2"
                      onClick={() => setStyleDraft({ ...styleDraft, icon_id: null })}
                    >
                      {t("panel.panels.clearIcon")}
                    </button>
                    <button
                      className="rounded-md border border-border px-3 py-1.5 text-xs text-muted hover:bg-surface-2"
                      onClick={() => setStyleDraft({ text: "", style: "", icon_id: null, ok: true })}
                    >
                      {t("panel.panels.resetStyle")}
                    </button>
                  </div>
                </div>
              </div>
            )}

            {activeTab === "buttons" && (
              <div className="space-y-1">
                <p className="mb-2 text-xs leading-relaxed text-muted">{t("panel.panels.buttonsTabHint")}</p>
                {buttonDefs(t).filter((def) => (def.key !== "usage_chart" || draft.usage_chart_supported) && (def.key !== "clients" || draft.client_list_supported)).map((def) => (
                  <div key={def.key} className="border-b border-border/50 py-2 last:border-0">
                    <Toggle
                      checked={draft.buttons[def.key]}
                      onChange={(checked) => setDraft({ ...draft, buttons: { ...draft.buttons, [def.key]: checked } })}
                      label={def.label}
                      hint={def.desc}
                    />
                  </div>
                ))}
                <div className="border-t border-border/50 py-2">
                  <Toggle
                    checked={draft.renewal.auto_renew_enabled}
                    onChange={(checked) =>
                      setDraft({ ...draft, renewal: { ...draft.renewal, auto_renew_enabled: checked } })
                    }
                    label={t("panel.panels.btn.autoRenew")}
                    hint={t("panel.panels.btnDesc.autoRenew")}
                  />
                </div>
              </div>
            )}

            {activeTab === "subscription" && (
              <div className="space-y-4">
                <div>
                  <FieldLabel>{t("panel.panels.defaultGroups")}</FieldLabel>
                  <div className="flex flex-wrap gap-1.5">
                    {(groupsQuery.data?.groups || []).map((group) => {
                      const selected = draft.subscription.default_group_ids.includes(group.id);
                      return (
                        <button
                          key={group.id}
                          onClick={() => {
                            const ids = selected
                              ? draft.subscription.default_group_ids.filter((id) => id !== group.id)
                              : [...draft.subscription.default_group_ids, group.id];
                            setDraft({ ...draft, subscription: { ...draft.subscription, default_group_ids: ids } });
                          }}
                          className={`rounded-md border px-2.5 py-1 text-xs font-medium transition-colors ${
                            selected ? "border-primary/40 bg-primary/12 text-primary" : "border-border text-muted"
                          }`}
                        >
                          {group.name} <span className="opacity-60">#{group.id}</span>
                        </button>
                      );
                    })}
                    {groupsQuery.isLoading && <span className="text-xs text-muted">{t("common.loading")}</span>}
                  </div>
                  <Hint>{t("panel.panels.defaultGroupsHint")}</Hint>
                </div>

                <Input
                  label={t("panel.panels.userLimit")}
                  inputMode="numeric"
                  value={draft.subscription.user_limit ?? ""}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      subscription: { ...draft.subscription, user_limit: e.target.value ? Number(e.target.value) : null },
                    })
                  }
                />

                <div>
                  <FieldLabel>{t("panel.panels.displayMode")}</FieldLabel>
                  <SegmentedControl
                    options={[
                      { value: "classic", label: t("panel.panels.displayClassic") },
                      { value: "duration_first", label: t("panel.panels.displayDuration") },
                    ]}
                    value={draft.subscription.display_mode}
                    onChange={(display_mode) => setDraft({ ...draft, subscription: { ...draft.subscription, display_mode } })}
                  />
                </div>

                <div>
                  <FieldLabel>{t("panel.panels.linkMode")}</FieldLabel>
                  <SegmentedControl
                    options={[
                      { value: "both", label: t("panel.panels.linkBoth") },
                      { value: "main", label: t("panel.panels.linkMain") },
                      { value: "tunnel", label: t("panel.panels.linkTunnel") },
                    ]}
                    value={draft.subscription.link_mode}
                    onChange={(link_mode) => setDraft({ ...draft, subscription: { ...draft.subscription, link_mode } })}
                  />
                </div>

                <div>
                  <Input
                    label={t("panel.panels.singleIndexes")}
                    ltr
                    value={draft.subscription.single_config_link_indexes}
                    onChange={(e) =>
                      setDraft({ ...draft, subscription: { ...draft.subscription, single_config_link_indexes: e.target.value } })
                    }
                  />
                  <Hint>{t("panel.panels.singleIndexesHint")}</Hint>
                </div>

                {hasResellers && (
                  <Input
                    label={t("panel.panels.adminLoginPath")}
                    ltr
                    value={draft.subscription.admin_login_path}
                    onChange={(e) => setDraft({ ...draft, subscription: { ...draft.subscription, admin_login_path: e.target.value } })}
                  />
                )}

                <div className="h-px bg-border/60" />

                {draft.node_prefixes_supported && (
                  <>
                    <div>
                      <FieldLabel>{t("panel.panels.nodePrefixes")}</FieldLabel>
                      <Hint>{t("panel.panels.nodePrefixesHint")}</Hint>
                      <div className="my-2 flex flex-wrap gap-1.5">
                        {draft.subscription.node_prefixes.map((prefix) => (
                          <span
                            key={prefix}
                            className="ltr-field flex items-center gap-1.5 rounded-md border border-primary/30 bg-primary/10 px-2 py-1 text-xs text-primary"
                          >
                            {prefix}
                            <button
                              onClick={() =>
                                setDraft({
                                  ...draft,
                                  subscription: {
                                    ...draft.subscription,
                                    node_prefixes: draft.subscription.node_prefixes.filter((p) => p !== prefix),
                                  },
                                })
                              }
                            >
                              <XIcon size={11} />
                            </button>
                          </span>
                        ))}
                      </div>
                      <div className="flex gap-2">
                        <Input
                          ltr
                          placeholder={t("panel.panels.nodePrefixPlaceholder")}
                          value={newPrefixDraft}
                          onChange={(e) => setNewPrefixDraft(e.target.value)}
                        />
                        <Button
                          size="sm"
                          variant="secondary"
                          onClick={() => {
                            const value = newPrefixDraft.trim();
                            if (!value || draft.subscription.node_prefixes.includes(value)) return;
                            setDraft({
                              ...draft,
                              subscription: { ...draft.subscription, node_prefixes: [...draft.subscription.node_prefixes, value] },
                            });
                            setNewPrefixDraft("");
                          }}
                        >
                          {t("panel.panels.addPrefix")}
                        </Button>
                      </div>
                    </div>

                    <Toggle
                      checked={draft.subscription.show_prefixes_in_locations}
                      onChange={(checked) =>
                        setDraft({ ...draft, subscription: { ...draft.subscription, show_prefixes_in_locations: checked } })
                      }
                      label={t("panel.panels.showPrefixes")}
                      hint={t("panel.panels.showPrefixesHint")}
                    />
                  </>
                )}

                <div className="h-px bg-border/60" />

                <div>
                  <FieldLabel>{t("panel.panels.locationsMode")}</FieldLabel>
                  <SegmentedControl
                    options={[
                      { value: "auto", label: t("panel.panels.locationsAuto") },
                      { value: "manual", label: t("panel.panels.locationsManual") },
                      { value: "hidden", label: t("panel.panels.locationsHidden") },
                    ]}
                    value={draft.subscription.locations_mode ?? "auto"}
                    onChange={(locations_mode) =>
                      setDraft({
                        ...draft,
                        subscription: {
                          ...draft.subscription,
                          locations_mode: locations_mode as PanelSubscriptionSettings["locations_mode"],
                        },
                      })
                    }
                  />
                  <Hint>{t("panel.panels.locationsModeHint")}</Hint>
                </div>

                {draft.subscription.locations_mode === "manual" && (
                  <label className="block">
                    <FieldLabel>{t("panel.panels.locationsList")}</FieldLabel>
                    <textarea
                      value={draft.subscription.locations_text ?? ""}
                      rows={6}
                      maxLength={3000}
                      placeholder={t("panel.panels.locationsPlaceholder")}
                      onChange={(event) =>
                        setDraft({
                          ...draft,
                          subscription: { ...draft.subscription, locations_text: event.target.value },
                        })
                      }
                      className="w-full resize-y rounded-md border border-border bg-surface px-3 py-2 text-sm text-text outline-none transition-[border-color,box-shadow] duration-200 placeholder:text-muted focus:border-primary focus:ring-4 focus:ring-primary/10"
                    />
                    <Hint>{t("panel.panels.locationsListHint")}</Hint>
                  </label>
                )}
              </div>
            )}

            {activeTab === "trial" && (
              <div className="space-y-4">
                <Toggle
                  checked={draft.trial.enabled}
                  onChange={(checked) => setDraft({ ...draft, trial: { ...draft.trial, enabled: checked } })}
                  label={t("panel.panels.trialEnabled")}
                  hint={t("panel.panels.trialTabHint")}
                />
                <div className="grid gap-3 sm:grid-cols-2">
                  <Input
                    label={t("panel.plans.volumeGb")}
                    inputMode="decimal"
                    value={draft.trial.volume_gb}
                    onChange={(e) => setDraft({ ...draft, trial: { ...draft.trial, volume_gb: Number(e.target.value) } })}
                  />
                  <Input
                    label={t("panel.common.periodDays")}
                    inputMode="numeric"
                    value={draft.trial.duration_days}
                    onChange={(e) => setDraft({ ...draft, trial: { ...draft.trial, duration_days: Number(e.target.value) } })}
                  />
                </div>
              </div>
            )}

            {activeTab === "renewal" && (
              <div className="space-y-4">
                <p className="text-xs leading-relaxed text-muted">{t("panel.panels.renewalTabHint")}</p>
                {draft.webhook_supported && (
                  <>
                    <Toggle
                      checked={draft.renewal.webhook_notifications_enabled}
                      onChange={(checked) =>
                        setDraft({ ...draft, renewal: { ...draft.renewal, webhook_notifications_enabled: checked } })
                      }
                      label={t("panel.panels.webhookMethod")}
                      hint={t("panel.panels.webhookMethodHint")}
                    />
                    <div className="flex items-start gap-2 rounded-md border border-danger/30 bg-danger/10 p-3">
                      <AlertTriangle size={15} className="mt-0.5 shrink-0 text-danger" />
                      <p className="text-xs font-semibold leading-relaxed text-danger">
                        {!draft.own_webhook
                          ? t("panel.panels.webhookWarning")
                          : draft.webhook_url
                            ? t("panel.panels.ownWebhookSteps", { events: draft.webhook_events.join(", ") })
                            : t("panel.panels.ownWebhookNoUrl")}
                      </p>
                    </div>
                  </>
                )}
                {draft.webhook_url && (
                  <div className="flex items-end gap-2">
                    <div className="min-w-0 flex-1">
                      <Input label={t("panel.panels.ownWebhookUrl")} value={draft.webhook_url} readOnly dir="ltr" />
                    </div>
                    <Button
                      variant="secondary"
                      onClick={() =>
                        void copyToClipboard(draft.webhook_url as string).then(
                          () => toast.show(t("panel.panels.ownWebhookCopied"), "success"),
                          () => undefined
                        )
                      }
                    >
                      <Copy size={14} />
                      {t("panel.panels.ownWebhookCopy")}
                    </Button>
                  </div>
                )}
                <div>
                  <FieldLabel>{t("panel.panels.volumeRenewMode")}</FieldLabel>
                  <SegmentedControl
                    options={[
                      { value: "cumulative", label: t("panel.panels.volumeCumulative") },
                      { value: "reset", label: t("panel.panels.volumeReset") },
                    ]}
                    value={draft.renewal.renew_volume_remaining_mode ? "reset" : "cumulative"}
                    onChange={(value) =>
                      setDraft({ ...draft, renewal: { ...draft.renewal, renew_volume_remaining_mode: value === "reset" } })
                    }
                  />
                  <Hint>{t("panel.panels.volumeRenewModeHint")}</Hint>
                </div>
                <div>
                  <FieldLabel>{t("panel.panels.timeRenewMode")}</FieldLabel>
                  <SegmentedControl
                    options={[
                      { value: "from_today", label: t("panel.panels.timeFromToday") },
                      { value: "add", label: t("panel.panels.timeAddAfterExpiry") },
                    ]}
                    value={draft.renewal.renew_time_add_mode ? "add" : "from_today"}
                    onChange={(value) =>
                      setDraft({ ...draft, renewal: { ...draft.renewal, renew_time_add_mode: value === "add" } })
                    }
                  />
                  <Hint>{t("panel.panels.timeRenewModeHint")}</Hint>
                </div>
                <div className="h-px bg-border/60" />
                <Toggle
                  checked={draft.renewal.expired_auto_delete_enabled}
                  onChange={(checked) =>
                    setDraft({ ...draft, renewal: { ...draft.renewal, expired_auto_delete_enabled: checked } })
                  }
                  label={t("panel.panels.expiredAutoDelete")}
                  hint={t("panel.panels.expiredAutoDeleteHint")}
                />
                <div>
                  <Input
                    label={t("panel.panels.expiredGraceDays")}
                    inputMode="numeric"
                    disabled={!draft.renewal.expired_auto_delete_enabled}
                    value={draft.renewal.expired_grace_days}
                    onChange={(e) =>
                      setDraft({ ...draft, renewal: { ...draft.renewal, expired_grace_days: Number(e.target.value) } })
                    }
                  />
                  <Hint>{t("panel.panels.expiredGraceDaysHint")}</Hint>
                </div>
              </div>
            )}

            {activeTab === "configImport" && code !== null && <ConfigImportTab code={code} />}

            {activeTab === "addons" && (
              <div className="space-y-4">
                <p className="text-xs leading-relaxed text-muted">{t("panel.panels.addonsTabHint")}</p>
                {showPlanErrors && (
                  <div className="flex items-start gap-2 rounded-md border border-danger/30 bg-danger/10 p-3">
                    <AlertTriangle size={15} className="mt-0.5 shrink-0 text-danger" />
                    <p className="text-xs font-semibold leading-relaxed text-danger">{t("panel.panels.plansInvalid")}</p>
                  </div>
                )}
                <div className="grid gap-3 lg:grid-cols-2">
                  <PlanListEditor
                    title={t("panel.panels.volumePlans")}
                    hint={t("panel.panels.volumePlansHint")}
                    icon={Database}
                    valueLabel={t("panel.panels.planVolumeGb")}
                    addLabel={t("panel.panels.addVolumePlan")}
                    integer={false}
                    rows={volumePlanRows}
                    showErrors={showPlanErrors}
                    onChange={setVolumePlanRows}
                  />
                  <PlanListEditor
                    title={t("panel.panels.timePlans")}
                    hint={t("panel.panels.timePlansHint")}
                    icon={Clock}
                    valueLabel={t("panel.panels.planDurationDays")}
                    addLabel={t("panel.panels.addTimePlan")}
                    integer
                    rows={timePlanRows}
                    showErrors={showPlanErrors}
                    onChange={setTimePlanRows}
                  />
                </div>
                <Hint>{t("panel.panels.planButtonsKept")}</Hint>
              </div>
            )}

            {activeTab === "features" && (
              <div className="space-y-4">
                <Toggle
                  checked={draft.sales.shop_enabled}
                  onChange={(checked) => setDraft({ ...draft, sales: { ...draft.sales, shop_enabled: checked } })}
                  label={t("panel.panels.shopSale")}
                  hint={t("panel.panels.shopSaleHint")}
                />
                <div className="h-px bg-border/60" />
                <Toggle
                  checked={draft.custom_buy.enabled}
                  onChange={(checked) => setDraft({ ...draft, custom_buy: { ...draft.custom_buy, enabled: checked } })}
                  label={t("panel.panels.customBuy")}
                  hint={t("panel.panels.customBuyHint")}
                />
                <div className="grid gap-3 sm:grid-cols-3">
                  <Input
                    label={t("panel.panels.customPriceGb")}
                    inputMode="numeric"
                    value={draft.custom_buy.price_per_gb}
                    onChange={(e) => setDraft({ ...draft, custom_buy: { ...draft.custom_buy, price_per_gb: Number(e.target.value) } })}
                  />
                  <Input
                    label={t("panel.panels.customPriceDay")}
                    inputMode="numeric"
                    value={draft.custom_buy.price_per_day}
                    onChange={(e) => setDraft({ ...draft, custom_buy: { ...draft.custom_buy, price_per_day: Number(e.target.value) } })}
                  />
                  <Input
                    label={t("panel.panels.customIpLimit")}
                    inputMode="numeric"
                    value={draft.custom_buy.ip_limit}
                    onChange={(e) => setDraft({ ...draft, custom_buy: { ...draft.custom_buy, ip_limit: Number(e.target.value) } })}
                  />
                  <Input
                    label={t("panel.panels.customMinGb")}
                    inputMode="decimal"
                    value={draft.custom_buy.min_gb}
                    onChange={(e) => setDraft({ ...draft, custom_buy: { ...draft.custom_buy, min_gb: Number(e.target.value) } })}
                  />
                  <Input
                    label={t("panel.panels.customMaxGb")}
                    inputMode="decimal"
                    value={draft.custom_buy.max_gb}
                    onChange={(e) => setDraft({ ...draft, custom_buy: { ...draft.custom_buy, max_gb: Number(e.target.value) } })}
                  />
                  <Input
                    label={t("panel.panels.customMinDays")}
                    inputMode="numeric"
                    value={draft.custom_buy.min_days}
                    onChange={(e) => setDraft({ ...draft, custom_buy: { ...draft.custom_buy, min_days: Number(e.target.value) } })}
                  />
                </div>
              </div>
            )}

            {activeTab === "reseller" && (
              <div className="space-y-4">
                <p className="text-xs leading-relaxed text-muted">{t("panel.panels.resellerTabHint")}</p>
                <Toggle
                  checked={draft.sales.reseller_enabled}
                  onChange={(checked) => setDraft({ ...draft, sales: { ...draft.sales, reseller_enabled: checked } })}
                  label={t("panel.panels.resellerSale")}
                  hint={t("panel.panels.resellerSaleHint")}
                />
                <div className="h-px bg-border/60" />
                <p className="rounded-md bg-surface-2 px-3 py-2 text-xs leading-relaxed text-muted">
                  {t("panel.resellerHub.settings.capacityMoved")}
                </p>
                <div className="h-px bg-border/60" />
                <p className="text-xs font-bold text-primary">{t("panel.panels.resellerButtonsTitle")}</p>
                <p className="text-xs text-muted">{t("panel.panels.resellerButtonsHint")}</p>
                {resellerButtonDefs(t).map((def) => (
                  <div key={def.key} className="border-b border-border/50 py-2 last:border-0">
                    <Toggle
                      checked={draft.reseller_buttons[def.key]}
                      onChange={(checked) =>
                        setDraft({ ...draft, reseller_buttons: { ...draft.reseller_buttons, [def.key]: checked } })
                      }
                      label={def.label}
                      hint={def.desc}
                    />
                  </div>
                ))}
              </div>
            )}
          </div>

          <div className="flex justify-end gap-2 border-t border-border pt-3">
            <Button size="sm" variant="ghost" onClick={onClose}>
              {t("panel.common.dismiss")}
            </Button>
            <Button size="sm" loading={saveSettings.isPending || saveStyle.isPending} onClick={handleSave}>
              <Check size={16} />
              {t("common.save")}
            </Button>
          </div>
        </div>
      )}
    </FormModal>
  );
}
