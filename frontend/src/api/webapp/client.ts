import i18n from "../../i18n";

const API_BASE = (import.meta.env.VITE_API_BASE as string | undefined) || "/api/webapp";

export interface AuthPayload {
  session_token?: string | null;
  init_data?: string | null;
}

export type ApiErrorKind = "network" | "http" | "rejected";

export interface ApiErrorInit {
  kind?: ApiErrorKind;
  status?: number;
  code?: string | null;
  /** Bot link the backend sent with the error, if any. */
  botUrl?: string | null;
}

export const SESSION_INVALID_CODE = "session_invalid";

export class ApiError extends Error {
  readonly kind?: ApiErrorKind;
  readonly status?: number;
  readonly code?: string | null;
  readonly botUrl?: string | null;

  constructor(message: string, init: ApiErrorInit = {}) {
    super(message);
    this.name = "ApiError";
    this.kind = init.kind;
    this.status = init.status;
    this.code = init.code;
    this.botUrl = init.botUrl;
  }
}

/** Set by AuthContext so a sliding-session renewal (X-Session-Token response header) can update stored state. */
let onTokenRenewed: ((token: string) => void) | null = null;

export function setTokenRenewedHandler(handler: ((token: string) => void) | null): void {
  onTokenRenewed = handler;
}

function handleTokenRenewal(res: Response): void {
  const renewed = res.headers.get("x-session-token");
  if (renewed) onTokenRenewed?.(renewed);
}

export async function parseJson(res: Response): Promise<unknown> {
  let text: string;
  try {
    text = await res.text();
  } catch {
    throw new ApiError(i18n.t("apiErrors.connectionFailed"), { kind: "network", status: res.status });
  }
  if (!text) return {};
  try {
    return JSON.parse(text);
  } catch {
    throw new ApiError(i18n.t("apiErrors.invalidResponse"), { kind: "http", status: res.status });
  }
}

/** Error codes the backend sends instead of a message; each maps to a translated text. */
const ERROR_CODE_KEYS: Record<string, string> = {
  internal_error: "apiErrors.internalError",
};

/** Turn a backend `error` (a message or a known code) into text for the user. */
export function apiErrorMessage(error: string | null | undefined, fallbackKey = "apiErrors.unknownError"): string {
  if (!error) return i18n.t(fallbackKey);
  const key = ERROR_CODE_KEYS[error];
  return key ? i18n.t(key) : error;
}

export function unwrap<
  T extends { ok: boolean; error?: string | null; error_code?: string | null; bot_url?: string | null },
>(
  payload: T,
  res: Response,
  fallbackKey?: string
): T {
  if (!payload.ok) {
    const kind: ApiErrorKind = res.ok && typeof payload.ok === "boolean" ? "rejected" : "http";
    throw new ApiError(apiErrorMessage(payload.error, fallbackKey), {
      kind,
      status: res.status,
      code: "error_code" in payload ? (payload.error_code ?? null) : undefined,
      botUrl: typeof payload.bot_url === "string" ? payload.bot_url : null,
    });
  }
  return payload;
}

export function isLegacySessionMessage(message: string): boolean {
  return message.includes("منقضی") || message.includes("توکن");
}

export function isAuthRejection(err: unknown): boolean {
  if (!(err instanceof ApiError)) return false;
  if (err.status === 401 || err.status === 403) return true;
  if (err.code !== undefined) return err.code === SESSION_INVALID_CODE;
  return err.kind === "rejected" && isLegacySessionMessage(err.message);
}

/** Put credentials in headers so they never land in URLs/query logs. */
export function authHeaders(auth?: AuthPayload | null): Record<string, string> {
  const headers: Record<string, string> = {};
  if (auth?.session_token) {
    headers.Authorization = `Bearer ${auth.session_token}`;
    headers["X-Session-Token"] = auth.session_token;
  }
  if (auth?.init_data) {
    headers["X-Telegram-Init-Data"] = auth.init_data;
  }
  return headers;
}

function stripAuthFields<T extends Record<string, unknown>>(body: T): Record<string, unknown> {
  const next: Record<string, unknown> = { ...body };
  delete next.session_token;
  delete next.init_data;
  return next;
}

function extractAuthFromBody(body: Record<string, unknown>): AuthPayload {
  return {
    session_token: typeof body.session_token === "string" ? body.session_token : null,
    init_data: typeof body.init_data === "string" ? body.init_data : null,
  };
}

export async function apiPost<TRes extends { ok: boolean; error?: string | null }>(
  path: string,
  body: object = {},
  auth?: AuthPayload | null
): Promise<TRes> {
  const raw = body as Record<string, unknown>;
  const resolvedAuth = auth ?? extractAuthFromBody(raw);
  const safeBody = stripAuthFields(raw);
  let res: Response;
  try {
    res = await fetch(`${API_BASE}${path}`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        ...authHeaders(resolvedAuth),
      },
      body: JSON.stringify(safeBody),
    });
  } catch {
    throw new ApiError(i18n.t("apiErrors.connectionFailed"), { kind: "network" });
  }
  handleTokenRenewal(res);
  const payload = (await parseJson(res)) as TRes;
  return unwrap(payload, res);
}

export async function apiGet<TRes extends { ok: boolean; error?: string | null }>(
  path: string,
  params: Record<string, string | number | undefined | null> = {},
  auth?: AuthPayload | null
): Promise<TRes> {
  const query = new URLSearchParams();
  let resolvedAuth = auth ?? null;
  for (const [key, value] of Object.entries(params)) {
    if (value === undefined || value === null) continue;
    if (key === "session_token" || key === "init_data") {
      resolvedAuth = {
        session_token: key === "session_token" ? String(value) : resolvedAuth?.session_token,
        init_data: key === "init_data" ? String(value) : resolvedAuth?.init_data,
      };
      continue;
    }
    query.set(key, String(value));
  }
  const qs = query.toString();
  let res: Response;
  try {
    res = await fetch(`${API_BASE}${path}${qs ? `?${qs}` : ""}`, {
      headers: { ...authHeaders(resolvedAuth) },
    });
  } catch {
    throw new ApiError(i18n.t("apiErrors.connectionFailed"), { kind: "network" });
  }
  handleTokenRenewal(res);
  const payload = (await parseJson(res)) as TRes;
  return unwrap(payload, res);
}

export async function apiPostForm<TRes extends { ok: boolean; error?: string | null }>(
  path: string,
  formData: FormData,
  auth?: AuthPayload | null
): Promise<TRes> {
  // Never keep secrets in multipart fields when headers are available.
  const fromForm: AuthPayload = {
    session_token: (formData.get("session_token") as string | null) || null,
    init_data: (formData.get("init_data") as string | null) || null,
  };
  formData.delete("session_token");
  formData.delete("init_data");
  const resolvedAuth = auth ?? fromForm;

  let res: Response;
  try {
    res = await fetch(`${API_BASE}${path}`, {
      method: "POST",
      headers: { ...authHeaders(resolvedAuth) },
      body: formData,
    });
  } catch {
    throw new ApiError(i18n.t("apiErrors.connectionFailed"), { kind: "network" });
  }
  handleTokenRenewal(res);
  const payload = (await parseJson(res)) as TRes;
  return unwrap(payload, res);
}
