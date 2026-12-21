import { useQueryClient } from "@tanstack/react-query";
import { createContext, useCallback, useContext, useEffect, useMemo, useState } from "react";
import { ApiError, authApi, isAuthRejection, isLegacySessionMessage, setTokenRenewedHandler } from "../api/webapp";
import type { ApiKeyLoginMode, UserProfile } from "../types/webapp";
import { getStoredInitData } from "../telegramInit";

const STORAGE_KEY = "webapp_session";

interface AuthContextType {
  sessionToken: string | null;
  initData: string | null;
  isTelegram: boolean;
  isAuthenticated: boolean;
  user: UserProfile | null;
  setToken: (token: string | null) => void;
  setUser: (user: UserProfile | null) => void;
  refreshUser: () => Promise<UserProfile | null>;
  clearSession: () => void;
  loading: boolean;
  apiKeyLoginMode: ApiKeyLoginMode;
}

const AuthContext = createContext<AuthContextType | null>(null);

function readInitData(): string | null {
  const stored = getStoredInitData();
  if (stored) return stored;
  return (typeof window !== "undefined" && window.Telegram?.WebApp?.initData) || null;
}

function shouldDropSession(err: unknown): boolean {
  if (err instanceof ApiError) return isAuthRejection(err);
  return err instanceof Error && isLegacySessionMessage(err.message);
}

export function AuthProvider({ children }: { children: React.ReactNode }) {
  const [sessionToken, setSessionToken] = useState<string | null>(null);
  const [initData, setInitData] = useState<string | null>(null);
  const [user, setUser] = useState<UserProfile | null>(null);
  const [loading, setLoading] = useState(true);
  const [apiKeyLoginMode, setApiKeyLoginMode] = useState<ApiKeyLoginMode>("none");
  // Cached queries (profile, balance methods with card details, …) are not keyed by account,
  // so drop them whenever the session ends; the next account fetches its own.
  const queryClient = useQueryClient();

  const isTelegram = !!initData;
  const isAuthenticated = !!sessionToken || !!initData;

  const setToken = useCallback((token: string | null) => {
    if (token) {
      localStorage.setItem(STORAGE_KEY, token);
      setSessionToken(token);
    } else {
      localStorage.removeItem(STORAGE_KEY);
      setSessionToken(null);
      queryClient.clear();
    }
  }, [queryClient]);

  const clearSession = useCallback(() => {
    localStorage.removeItem(STORAGE_KEY);
    setSessionToken(null);
    setUser(null);
    queryClient.clear();
  }, [queryClient]);

  const refreshUser = useCallback(async (): Promise<UserProfile | null> => {
    try {
      if (initData) {
        const res = await authApi.getInfoWithInitData(initData);
        setApiKeyLoginMode(res.api_key_login_mode);
        if (res.user) {
          setUser(res.user);
          return res.user;
        }
        setUser(null);
        return null;
      }
      if (sessionToken) {
        const res = await authApi.getInfoSession(sessionToken);
        setApiKeyLoginMode(res.api_key_login_mode);
        if (res.user) {
          setUser(res.user);
          return res.user;
        }
        clearSession();
        return null;
      }
      return null;
    } catch (err) {
      if (!shouldDropSession(err)) {
        return null;
      }
      if (initData) {
        setUser(null);
      } else if (sessionToken) {
        clearSession();
      }
      return null;
    }
  }, [initData, sessionToken, clearSession]);

  useEffect(() => {
    let active = true;

    let data = readInitData();
    if (data) {
      if (!active) return;
      setInitData(data);
      window.Telegram?.WebApp?.ready?.();
      window.Telegram?.WebApp?.expand?.();
      setLoading(false);
      return;
    }

    const token = localStorage.getItem(STORAGE_KEY);
    if (token) {
      if (!active) return;
      setSessionToken(token);
      setLoading(false);
      return;
    }

    const ua = navigator.userAgent.toLowerCase();
    const inTg = ua.includes("telegram") || !!window.Telegram?.WebApp;
    if (!inTg) {
      if (!active) return;
      setLoading(false);
      return;
    }

    const t = setTimeout(() => {
      if (!active) return;
      data = readInitData();
      if (data) {
        setInitData(data);
        window.Telegram?.WebApp?.ready?.();
        window.Telegram?.WebApp?.expand?.();
      }
      setLoading(false);
    }, 150);
    return () => {
      active = false;
      clearTimeout(t);
    };
  }, []);

  useEffect(() => {
    if (loading || !isAuthenticated) return;
    void refreshUser();
  }, [loading, isAuthenticated, refreshUser]);

  useEffect(() => {
    // Backend slides an active session's expiry forward via this header;
    // persist it so activity keeps the user logged in without a hard 14-day cliff.
    setTokenRenewedHandler(setToken);
    return () => setTokenRenewedHandler(null);
  }, [setToken]);

  const value = useMemo<AuthContextType>(
    () => ({
      sessionToken,
      initData,
      isTelegram,
      isAuthenticated,
      user,
      setToken,
      setUser,
      refreshUser,
      clearSession,
      loading,
      apiKeyLoginMode,
    }),
    [
      sessionToken,
      initData,
      isTelegram,
      isAuthenticated,
      user,
      setToken,
      refreshUser,
      clearSession,
      loading,
      apiKeyLoginMode,
    ]
  );

  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>;
}

export function useAuth() {
  const ctx = useContext(AuthContext);
  if (!ctx) throw new Error("useAuth must be used within AuthProvider");
  return ctx;
}
