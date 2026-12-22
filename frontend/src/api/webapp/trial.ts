import type { TrialClaimRequest, TrialClaimResponse, TrialOptionsResponse, WebAppAuthRequest } from "../../types/webapp";
import { apiPost } from "./client";

export function getTrialOptions(body: WebAppAuthRequest) {
  return apiPost<TrialOptionsResponse>("/trial/options", body);
}

export function claimTrial(body: TrialClaimRequest) {
  return apiPost<TrialClaimResponse>("/trial/claim", body);
}
