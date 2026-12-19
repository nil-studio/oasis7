// The issuer independently checks the peer, Host, Origin and forwarding headers.
// Keep local test identity out of every other page, including during startup.
export function isEnabledFlag(searchParams, name) {
  const value = String(searchParams.get(name) || "").trim().toLowerCase();
  return value === "1" || value === "true" || value === "yes" || value === "on";
}

export function isHostedTestLoginOptedIn(locationRef, params = new URLSearchParams(locationRef?.search)) {
  const host = String(locationRef?.hostname || "").toLowerCase();
  const loopback = host === "localhost" || host === "[::1]" || host === "::1"
    || /^127(?:\.\d{1,3}){3}$/.test(host);
  return loopback && isEnabledFlag(params, "hosted_test_login");
}
