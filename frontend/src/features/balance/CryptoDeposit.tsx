import { useEffect, useState } from "react";
import QRCode from "qrcode";
import { useTranslation } from "react-i18next";
import { PageHeader } from "../../components/layout/PageHeader";
import { Button, Card, Input } from "../../components/ui";
import { useToast } from "../../components/ui/Toast";
import type { CryptoCurrency } from "../../types/webapp";
import { copyToClipboard, formatNumber } from "../../lib/format";
import { useBalanceMethodsQuery, useDepositCryptoMutation } from "../../queries/useBalance";

function parseAmount(value: string): number {
  return parseInt(value.replace(/,/g, ""), 10) || 0;
}

// Nano payment URIs carry the amount in raw (1 XNO = 10^30 raw), not in XNO.
function xnoToRaw(amount: string): string {
  const fixed = /e/i.test(amount) ? Number(amount).toFixed(6) : amount.trim();
  const [whole, frac = ""] = fixed.split(".");
  const raw = `${whole}${frac.padEnd(30, "0").slice(0, 30)}`.replace(/^0+/, "");
  return raw || "0";
}

function paymentUri(currency: string, address: string, amount: string): string {
  if (currency.toLowerCase() === "nano") return `nano:${address}?amount=${xnoToRaw(amount)}`;
  return `${currency}:${address}?amount=${amount}`;
}

export default function CryptoDeposit() {
  const { t } = useTranslation();
  const { data: methods } = useBalanceMethodsQuery();
  const deposit = useDepositCryptoMutation();
  const { show } = useToast();
  const [picked, setPicked] = useState<CryptoCurrency | null>(null);
  const [amount, setAmount] = useState("");
  const [qrDataUrl, setQrDataUrl] = useState<string | null>(null);

  const options = methods?.crypto_currencies ?? [];
  const currency = picked && options.includes(picked) ? picked : options[0];
  const result = deposit.data;
  const resultCurrency = result?.currency
    ? t(`cryptoDeposit.currency.${result.currency}`, { defaultValue: result.currency.toUpperCase() })
    : "";
  const min = methods?.crypto_deposit_min ?? 0;
  const max = methods?.crypto_deposit_max ?? 0;

  useEffect(() => {
    if (!result?.wallet_address || !result.amount_crypto || !result.currency) {
      setQrDataUrl(null);
      return;
    }
    const payload = paymentUri(result.currency, result.wallet_address, result.amount_crypto);
    void QRCode.toDataURL(payload, { width: 176, margin: 1 }).then(setQrDataUrl).catch(() => setQrDataUrl(null));
  }, [result?.wallet_address, result?.amount_crypto, result?.currency]);

  async function handleSubmit() {
    if (!currency) return;
    const value = parseAmount(amount);
    if (value < min || value > max) {
      show(t("cryptoDeposit.amountRangeError", { min: formatNumber(min), max: formatNumber(max) }), "error");
      return;
    }
    try {
      await deposit.mutateAsync({ amount: value, currency });
    } catch (err) {
      show(err instanceof Error ? err.message : t("cryptoDeposit.genericError"), "error");
    }
  }

  return (
    <div>
      <PageHeader title={t("cryptoDeposit.title")} back="/balance" />

      {result?.ok ? (
        <Card className="space-y-4 p-5">
          <p className="font-medium text-success">{t("cryptoDeposit.invoiceCreated")}</p>
          {result.order_id != null && (
            <p className="text-sm text-muted">
              {t("cryptoDeposit.invoiceNumber")}: <span className="font-mono text-text">{result.order_id}</span>
            </p>
          )}
          {result.wallet_address && (
            <div>
              <p className="text-sm text-muted">{t("cryptoDeposit.walletAddress")}</p>
              <p className="break-all font-mono text-sm text-text">{result.wallet_address}</p>
              <Button
                variant="secondary"
                size="sm"
                className="mt-2"
                onClick={() => void copyToClipboard(result.wallet_address!)}
              >
                {t("cryptoDeposit.copyAddress")}
              </Button>
            </div>
          )}
          {result.amount_crypto && (
            <div>
              <p className="text-sm text-muted">{t("cryptoDeposit.amountFor", { currency: resultCurrency })}</p>
              <p className="font-mono text-lg text-text">{result.amount_crypto}</p>
              <Button
                variant="secondary"
                size="sm"
                className="mt-2"
                onClick={() => void copyToClipboard(result.amount_crypto!)}
              >
                {t("cryptoDeposit.copyAmount")}
              </Button>
            </div>
          )}
          {qrDataUrl && (
            <div className="flex justify-center pt-2">
              <img src={qrDataUrl} alt="QR" className="h-44 w-44 rounded-lg" />
            </div>
          )}
          <p className="text-xs text-muted">{t("cryptoDeposit.paymentDeadline")}</p>
        </Card>
      ) : methods && !currency ? (
        <Card className="p-5">
          <p className="text-sm text-muted">{t("cryptoDeposit.noWallet")}</p>
        </Card>
      ) : (
        <div className="space-y-4">
          <div>
            <p className="mb-2 text-sm text-muted">{t("cryptoDeposit.currencyType")}</p>
            <div className="flex flex-wrap gap-2">
              {options.map((c) => (
                <Button
                  key={c}
                  type="button"
                  size="sm"
                  variant={currency === c ? "primary" : "secondary"}
                  onClick={() => setPicked(c)}
                >
                  {t(`cryptoDeposit.currency.${c}`)}
                </Button>
              ))}
            </div>
          </div>
          <p className="text-sm text-muted">
            {t("cryptoDeposit.amountRange", { min: formatNumber(min), max: formatNumber(max) })}
            {methods?.crypto_bonus_percent ? t("cryptoDeposit.bonus", { percent: methods.crypto_bonus_percent }) : ""}
          </p>
          <Input
            inputMode="numeric"
            placeholder={t("cryptoDeposit.amountPlaceholder")}
            value={amount}
            onChange={(e) => setAmount(e.target.value.replace(/\D/g, ""))}
          />
          <Button fullWidth loading={deposit.isPending} onClick={() => void handleSubmit()}>
            {t("cryptoDeposit.createInvoice")}
          </Button>
        </div>
      )}
    </div>
  );
}
