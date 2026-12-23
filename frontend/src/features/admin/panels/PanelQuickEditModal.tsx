import { Check } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button, Input } from "../../../components/ui";
import { SegmentedControl } from "../../../components/ui/Select";
import { FormModal, Toggle } from "../components";
import { panelPanelsApi } from "../../../api/panel";
import type { PanelSaveRequest, PanelTypeOption } from "../../../types/panel";
import { usePanelAction } from "../../../queries/usePanelApi";

export type PanelDraft = Omit<PanelSaveRequest, "session_token" | "init_data">;

export const EMPTY_PANEL_DRAFT: PanelDraft = {
  code: null,
  name: "",
  base_url: "",
  tunnel_url: "",
  panel_type: "pasarguard",
  auth_type: "password",
  username: "",
  secret: "",
  enable: true,
  test_enabled: false,
  test_volume_gb: 2,
  test_duration_days: 3,
};

export interface PanelQuickEditModalProps {
  draft: PanelDraft | null;
  panelTypes: PanelTypeOption[];
  onClose: () => void;
  onChange: (draft: PanelDraft) => void;
}

export function PanelQuickEditModal({ draft, panelTypes, onClose, onChange }: PanelQuickEditModalProps) {
  const { t } = useTranslation();
  const save = usePanelAction(panelPanelsApi.savePanel, {
    invalidate: [["panels"], ["plans"], ["dashboard"]],
  });

  const panelType = panelTypes.find((type) => type.value === draft?.panel_type);
  const tokenOnly = panelType?.password_login === false;
  const required = panelType?.required_permissions || [];
  const optional = panelType?.optional_permissions || [];

  const chooseType = (value: string) => {
    if (!draft) return;
    const type = panelTypes.find((item) => item.value === value);
    onChange({
      ...draft,
      panel_type: value,
      auth_type: type?.password_login === false ? "api_key" : EMPTY_PANEL_DRAFT.auth_type,
      username: "",
      secret: "",
    });
  };

  return (
    <FormModal
      open={draft !== null}
      onClose={onClose}
      title={draft?.code ? t("panel.panels.editTitle", { name: draft.name }) : t("panel.common.addPanel")}
    >
      {draft && (
        <div className="space-y-3">
          <Input
            label={t("panel.panels.panelName")}
            value={draft.name}
            onChange={(event) => onChange({ ...draft, name: event.target.value })}
          />
          <p className="-mt-2 text-xs text-muted">{t("panel.panels.nameEmojiHint")}</p>

          {!draft.code && panelTypes.length > 1 && (
            <label className="block w-full text-sm">
              <span className="mb-1.5 block text-muted">{t("panel.panels.panelType")}</span>
              <SegmentedControl
                options={panelTypes.map((type) => ({ value: type.value, label: type.label }))}
                value={draft.panel_type || ""}
                onChange={chooseType}
              />
            </label>
          )}

          {!tokenOnly && (
            <label className="block w-full text-sm">
              <span className="mb-1.5 block text-muted">{t("panel.panels.authType")}</span>
              <SegmentedControl
                options={[
                  { value: "api_key", label: t("panel.common.apiKey") },
                  { value: "password", label: t("panel.panels.usernamePassword") },
                ]}
                value={draft.auth_type || "password"}
                onChange={(auth_type) => onChange({ ...draft, auth_type })}
              />
            </label>
          )}

          {draft.auth_type === "password" && (
            <Input
              label={t("panel.panels.panelUsername")}
              ltr
              value={draft.username || ""}
              onChange={(event) => onChange({ ...draft, username: event.target.value })}
            />
          )}
          <Input
            label={draft.auth_type === "api_key" ? t("panel.common.apiKey") : t("panel.panels.password")}
            type="password"
            ltr
            autoComplete="new-password"
            placeholder={draft.code ? t("panel.panels.changeHint") : ""}
            value={draft.secret || ""}
            onChange={(event) => onChange({ ...draft, secret: event.target.value })}
          />
          {required.length > 0 && (
            <div className="space-y-1.5 rounded-md border border-border bg-surface-2/40 p-3 text-xs">
              <p className="font-semibold text-text">{t("panel.panels.tokenPermissions")}</p>
              <ul className="space-y-1">
                {required.map((name) => (
                  <li key={name} className="flex items-center gap-1.5 text-text">
                    <Check size={13} className="shrink-0 text-success" />
                    <span dir="ltr">{name}</span>
                  </li>
                ))}
              </ul>
              {optional.length > 0 && (
                <p className="text-muted">
                  {t("panel.panels.tokenOptionalPermissions")} <span dir="ltr">{optional.join(", ")}</span>
                </p>
              )}
            </div>
          )}
          <Input
            label={t("panel.panels.url")}
            ltr
            placeholder={tokenOnly ? "https://panel.example.com:2053/secret-path" : "https://panel.example.com"}
            value={draft.base_url}
            onChange={(event) => onChange({ ...draft, base_url: event.target.value })}
          />
          {tokenOnly && <p className="-mt-2 text-xs text-muted">{t("panel.panels.fullUrlHint")}</p>}
          <Input
            label={t("panel.panels.tunnelUrl")}
            ltr
            value={draft.tunnel_url || ""}
            onChange={(event) => onChange({ ...draft, tunnel_url: event.target.value })}
          />
          <Toggle
            checked={draft.enable ?? true}
            onChange={(enable) => onChange({ ...draft, enable })}
            label={t("panel.panels.enabled")}
            hint={t("panel.panels.enabledHint")}
          />
          <p className="text-xs text-muted">{t("panel.panels.verifyNote")}</p>
          {(!draft.name.trim() || !draft.base_url.trim()) && (
            <p className="text-xs text-muted">{t("panel.panels.saveRequiredHint")}</p>
          )}
          <div className="flex justify-end gap-2 pt-1">
            <Button size="sm" variant="ghost" onClick={onClose}>
              {t("panel.common.dismiss")}
            </Button>
            <Button
              size="sm"
              loading={save.isPending}
              disabled={!draft.name.trim() || !draft.base_url.trim()}
              onClick={() => save.mutate(draft, { onSuccess: () => onClose() })}
            >
              <Check size={16} />
              {t("common.save")}
            </Button>
          </div>
        </div>
      )}
    </FormModal>
  );
}
