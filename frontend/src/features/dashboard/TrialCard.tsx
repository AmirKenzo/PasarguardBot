import { useNavigate } from "react-router-dom";
import { Gift } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button, Card, IconBadge } from "../../components/ui";
import { useToast } from "../../components/ui/Toast";
import { formatNumber } from "../../lib/format";
import { useTrialClaimMutation, useTrialOptionsQuery } from "../../queries/useTrial";

/** Free trial offer on the dashboard. Shown only when the bot's own trial rules allow one. */
export function TrialCard() {
  const { t } = useTranslation();
  const toast = useToast();
  const navigate = useNavigate();
  const { data } = useTrialOptionsQuery();
  const claim = useTrialClaimMutation();

  if (data?.reason !== "eligible" || !data.offers.length) return null;

  const take = (panelCode: number) => {
    claim.mutate(panelCode, {
      onSuccess: (res) => {
        toast.show(t("trial.claimed"), "success");
        navigate(res.service_code ? `/services/${res.service_code}` : "/services");
      },
      onError: (err) => toast.show((err as Error).message, "error"),
    });
  };

  return (
    <Card className="mb-6 space-y-3 p-4">
      <div className="flex items-center gap-3">
        <IconBadge icon={Gift} tone="primary" size="sm" />
        <div className="min-w-0">
          <p className="font-semibold text-text">{t("trial.title")}</p>
          <p className="text-xs text-muted">{t("trial.hint")}</p>
        </div>
      </div>
      {data.offers.map((offer) => (
        <div key={offer.panel_code} className="flex items-center justify-between gap-3 rounded-md bg-surface-2 px-3 py-2 ring-1 ring-border">
          <div className="min-w-0 text-sm">
            <p className="truncate font-medium text-text">{offer.name}</p>
            <p className="text-xs text-muted">
              {t("trial.offer", { gb: formatNumber(offer.gb), days: formatNumber(offer.days) })}
            </p>
          </div>
          <Button size="sm" loading={claim.isPending && claim.variables === offer.panel_code} disabled={claim.isPending} onClick={() => take(offer.panel_code)}>
            {t("trial.get")}
          </Button>
        </div>
      ))}
    </Card>
  );
}
