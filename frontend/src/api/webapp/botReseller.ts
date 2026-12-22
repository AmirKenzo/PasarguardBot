import type {
  BotResellerCreateRequest,
  BotResellerEditRequest,
  BotResellerExtendRequest,
  BotResellerOffersResponse,
  BotResellerOk,
  BotResellerRenewAlertsRequest,
  BotResellerRequestRequest,
  BotResellerStateResponse,
  BotResellerToggleRequest,
  BotResellerUsageResponse,
  BotResellerUserRequest,
  BotResellerUserResponse,
  BotResellerUsersRequest,
  BotResellerUsersResponse,
  WebAppAuthRequest,
} from "../../types/webapp";
import { apiPost } from "./client";

export function getState(body: WebAppAuthRequest) {
  return apiPost<BotResellerStateResponse>("/bot-reseller/state", body);
}

export function listUsers(body: BotResellerUsersRequest) {
  return apiPost<BotResellerUsersResponse>("/bot-reseller/users", body);
}

export function getUser(body: BotResellerUserRequest) {
  return apiPost<BotResellerUserResponse>("/bot-reseller/user", body);
}

export function createUser(body: BotResellerCreateRequest) {
  return apiPost<BotResellerUserResponse>("/bot-reseller/user/create", body);
}

export function editUser(body: BotResellerEditRequest) {
  return apiPost<BotResellerOk>("/bot-reseller/user/edit", body);
}

export function extendUser(body: BotResellerExtendRequest) {
  return apiPost<BotResellerOk>("/bot-reseller/user/extend", body);
}

export function toggleUser(body: BotResellerToggleRequest) {
  return apiPost<BotResellerOk>("/bot-reseller/user/toggle", body);
}

export function revokeLink(body: BotResellerUserRequest) {
  return apiPost<BotResellerUserResponse>("/bot-reseller/user/revoke", body);
}

export function resetUsage(body: BotResellerUserRequest) {
  return apiPost<BotResellerOk>("/bot-reseller/user/reset", body);
}

export function deleteUser(body: BotResellerUserRequest) {
  return apiPost<BotResellerOk>("/bot-reseller/user/delete", body);
}

export function setRenewAlerts(body: BotResellerRenewAlertsRequest) {
  return apiPost<BotResellerOk>("/bot-reseller/renew-alerts", body);
}

export function getUsage(body: WebAppAuthRequest) {
  return apiPost<BotResellerUsageResponse>("/bot-reseller/usage", body);
}

export function getOffers(body: WebAppAuthRequest) {
  return apiPost<BotResellerOffersResponse>("/bot-reseller/offers", body);
}

export function requestService(body: BotResellerRequestRequest) {
  return apiPost<BotResellerOk>("/bot-reseller/request", body);
}
