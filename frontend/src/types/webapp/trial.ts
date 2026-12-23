/** Mirrors crates/api/src/models/webapp/trial.rs */
import type { WebAppAuthRequest } from "./common";

/** Why a trial is or is not offered; the bot's own rules decide it. */
export type TrialReason = "eligible" | "claimed" | "membership" | "phone" | "unavailable";

export interface TrialOffer {
  panel_code: number;
  name: string;
  gb: number;
  days: number;
}

export interface TrialOptionsResponse {
  ok: boolean;
  error?: string | null;
  reason: TrialReason;
  offers: TrialOffer[];
}

export interface TrialClaimRequest extends WebAppAuthRequest {
  panel_code: number;
}

export interface TrialClaimResponse {
  ok: boolean;
  error?: string | null;
  service_code?: number | null;
}
