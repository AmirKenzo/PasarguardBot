import { Link2, Send } from "lucide-react";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Sheet } from "../../components/ui/Sheet";
import { Spinner } from "../../components/ui/Spinner";
import { useTelegram } from "../../hooks/useTelegram";
import { configLinksFromUrls, telegramProxyOpenUrl } from "../../lib/serviceHelpers";
import { copyToClipboard } from "../../lib/format";
import { useConfigLinksQuery } from "../../queries/useServices";
import type { WebAppConfigLinkItem } from "../../types/webapp";

export interface ConfigLinksSheetProps {
  open: boolean;
  onClose: () => void;
  code: number;
  username: string;
  fallbackLinks?: string[];
}

export function ConfigLinksSheet({ open, onClose, code, username, fallbackLinks }: ConfigLinksSheetProps) {
  const { t } = useTranslation();
  const { webApp, openLink } = useTelegram();
  const { data, isLoading, error } = useConfigLinksQuery(code, open);
  const [copied, setCopied] = useState<number | null>(null);
  const [links, setLinks] = useState<WebAppConfigLinkItem[]>([]);

  useEffect(() => {
    if (!open) return;
    if (data?.links?.length) {
      setLinks(data.links);
      return;
    }
    const fallback = configLinksFromUrls(fallbackLinks ?? []);
    setLinks(fallback);
  }, [open, data?.links, fallbackLinks]);

  return (
    <Sheet open={open} onClose={onClose} title={t("configLinks.title")}>
      <p className="mb-3 text-xs text-muted">
        {username} · {t("configLinks.hint")}
      </p>
      {error && <p className="mb-3 text-sm text-danger">{(error as Error).message}</p>}
      {isLoading ? (
        <div className="flex justify-center py-10">
          <Spinner />
        </div>
      ) : links.length === 0 ? (
        <p className="py-8 text-center text-sm text-muted">{t("configLinks.noLinks")}</p>
      ) : (
        <div className="max-h-[55vh] space-y-2 overflow-y-auto pe-0.5">
          {links.map((item) => {
            // Telegram proxies are added in one tap instead of being copied.
            const proxyUrl = telegramProxyOpenUrl(item.url);
            return (
              <button
                key={item.index}
                type="button"
                onClick={() => {
                  if (proxyUrl) {
                    if (webApp?.openTelegramLink) webApp.openTelegramLink(proxyUrl);
                    else openLink(proxyUrl);
                    return;
                  }
                  void copyToClipboard(item.url).then(() => {
                    setCopied(item.index);
                    window.setTimeout(() => setCopied((c) => (c === item.index ? null : c)), 1600);
                  });
                }}
                className={`flex w-full items-center gap-3 rounded-md border px-3.5 py-3 text-start transition ${
                  copied === item.index
                    ? "border-success/40 bg-success/10"
                    : "border-border bg-surface hover:border-primary/35 hover:bg-primary/5"
                }`}
              >
                <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-md bg-primary/10 text-primary">
                  {proxyUrl ? <Send size={16} /> : <Link2 size={16} />}
                </div>
                <div className="min-w-0 flex-1">
                  <p className="truncate text-sm font-semibold text-text">{item.name}</p>
                  <p className="mt-0.5 text-2xs text-muted">
                    {proxyUrl
                      ? t("configLinks.tapToAddProxy")
                      : copied === item.index
                        ? t("configLinks.copied")
                        : t("configLinks.clickToCopy")}
                  </p>
                </div>
              </button>
            );
          })}
        </div>
      )}
    </Sheet>
  );
}
