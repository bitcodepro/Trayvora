import {useState, useRef, useEffect, type RefObject} from "react";
import type {AccountAgent, AccountRow} from "./AccountReadiness";
import {invoke} from "@tauri-apps/api/core";

export function useAgentAccounts(readinessScope: string, activeId: RefObject<string|null>){
  const readinessScopeRef = useRef(readinessScope);
  readinessScopeRef.current = readinessScope;
  const [readiness, setReadiness] = useState<{
    scope: string;
    rows: AccountRow[];
  } | null>(null);
  const [readinessError, setReadinessError] = useState("");
  const [accountLogin, setAccountLogin] = useState<
    { scope: string; agent: AccountAgent; routeId: string }[]
  >([]);
  const readinessVersion = useRef(0);
  const accountLoginLocks = useRef(new Set<string>());
  const pendingAccounts: AccountRow[] = (
    ["codex", "claude"] as AccountAgent[]
  ).map((agent) => ({
    agent,
    routeId: "",
    profileLabel: "Checking active account route…",
    status: {
      state: "checking",
      summary: "Checking the account for this discussion.",
    },
  }));
  const accounts = pendingAccounts.map(
    (row) =>
      (readiness?.scope === readinessScope &&
        readiness.rows.find((next) => next.agent === row.agent)) ||
      row,
  );
  async function checkAccounts(
    agent?: AccountAgent,
    refresh = false,
    keepError = false,
  ) {
    const scope = readinessScopeRef.current;
    const version = ++readinessVersion.current;
    try {
      const rows = await invoke<AccountRow[]>("agent_readiness", {
        id: activeId.current,
        agent: agent ?? null,
        refresh,
      });
      if (
        scope !== readinessScopeRef.current ||
        version !== readinessVersion.current
      )
        return;
      setReadiness((previous) => ({
        scope,
        rows: agent
          ? (previous?.scope === scope ? previous.rows : pendingAccounts).map(
              (row) => rows.find((next) => next.agent === row.agent) ?? row,
            )
          : rows,
      }));
      if (!keepError) setReadinessError("");
    } catch (error) {
      if (
        scope !== readinessScopeRef.current ||
        version !== readinessVersion.current
      )
        return;
      setReadinessError(String(error));
      setReadiness((previous) =>
        previous?.scope === scope
          ? previous
          : {
              scope,
              rows: (["codex", "claude"] as AccountAgent[]).map((agent) => ({
                agent,
                routeId: "",
                profileLabel: "Account route unavailable",
                status: {
                  state: "unknown",
                  summary:
                    "Account status could not be checked. Refresh to try again.",
                },
              })),
            },
      );
    }
  }
  useEffect(() => {
    setReadinessError("");
    void checkAccounts();
    const onVisible = () => {
      if (document.visibilityState === "visible") void checkAccounts();
    };
    const timer = setInterval(onVisible, 30_000);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [readinessScope]);
  async function signInAccount(agent: AccountAgent) {
    const scope = readinessScopeRef.current;
    const row = accounts.find((row) => row.agent === agent);
    const lockKey = scope + agent;
    if (!row?.routeId || accountLoginLocks.current.has(lockKey)) return;
    accountLoginLocks.current.add(lockKey);
    const login = { scope, agent, routeId: row.routeId };
    setAccountLogin((previous) => [...previous, login]);
    setReadinessError("");
    try {
      const result = await invoke<AccountRow>("begin_account_login", {
        id: activeId.current,
        agent,
        routeId: row.routeId,
      });
      if (scope === readinessScopeRef.current) {
        setReadiness((previous) =>
          previous?.scope === scope
            ? {
                scope,
                rows: previous.rows.map((item) =>
                  item.agent === agent ? result : item,
                ),
              }
            : previous,
        );
      }
    } catch (error) {
      if (scope === readinessScopeRef.current) setReadinessError(String(error));
    } finally {
      accountLoginLocks.current.delete(lockKey);
      setAccountLogin((previous) => previous.filter((item) => item !== login));
      if (scope === readinessScopeRef.current)
        void checkAccounts(agent, true, true);
    }
  }
  async function cancelAccountLogin(agent: AccountAgent) {
    const scope = readinessScopeRef.current;
    const login = accountLogin.find(
      (item) => item.scope === scope && item.agent === agent,
    );
    if (!login) return;
    try {
      await invoke("cancel_account_login", { agent, routeId: login.routeId });
    } catch (error) {
      if (scope === readinessScopeRef.current) setReadinessError(String(error));
    }
  }

  const [signingOut, setSigningOut] = useState<
    Partial<Record<AccountAgent, boolean>>
  >({});
  async function signOutAccount(agent: AccountAgent) {
    const scope = readinessScopeRef.current;
    const row = accounts.find((row) => row.agent === agent);
    const lockKey = scope + agent;
    if (!row?.routeId || accountLoginLocks.current.has(lockKey)) return;
    accountLoginLocks.current.add(lockKey);
    setSigningOut((previous) => ({ ...previous, [agent]: true }));
    setReadinessError("");
    try {
      const result = await invoke<AccountRow>("account_sign_out", {
        id: activeId.current,
        agent,
        routeId: row.routeId,
      });
      if (scope === readinessScopeRef.current)
        setReadiness((previous) =>
          previous?.scope === scope
            ? {
                scope,
                rows: previous.rows.map((item) =>
                  item.agent === agent ? result : item,
                ),
              }
            : previous,
        );
    } catch (error) {
      if (scope === readinessScopeRef.current) setReadinessError(String(error));
    } finally {
      accountLoginLocks.current.delete(lockKey);
      setSigningOut((previous) => ({ ...previous, [agent]: false }));
      if (scope === readinessScopeRef.current)
        void checkAccounts(agent, true, true);
    }
  }
  return {accounts, signOutAccount, signingOut, accountLogin, checkAccounts, signInAccount, cancelAccountLogin, readinessError};
}
