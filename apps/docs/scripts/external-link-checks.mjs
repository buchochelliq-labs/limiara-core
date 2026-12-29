// Names that no public site can have (RFC 2606 and RFC 6761), as the examples in the
// documentation use them: nothing answers there, so there is nothing to check.
const EXAMPLE_HOST = /(?:^|\.)(?:localhost|example|test|invalid|example\.(?:com|net|org))$/;
const LOOPBACK_HOST = /^(?:127(?:\.\d{1,3}){3}|0\.0\.0\.0|\[::1?\])$/;

export function isExampleUrl(value) {
  const { hostname } = new URL(value);
  if (hostname.startsWith("[")) return LOOPBACK_HOST.test(hostname);
  return !hostname.includes(".") || LOOPBACK_HOST.test(hostname) || EXAMPLE_HOST.test(hostname);
}

/** Every web address in a Markdown text, without its fragment. */
export function linksIn(source) {
  const links = new Set();
  // A backtick ends the inline code an address stands in and is never part of it.
  for (const match of source.matchAll(/https?:\/\/[^\s<>"')\]`]+/g)) {
    try {
      const url = new URL(match[0].replace(/[.,;:]$/, ""));
      url.hash = "";
      links.add(url.toString());
    } catch {
      // Malformed links are handled by the Markdown source checker where applicable.
    }
  }
  return links;
}

const TRANSIENT_HTTP_STATUSES = new Set([408, 425, 429]);
const ACCEPTED_HTTP_STATUSES = new Set([401, 403]);

export function redactUrl(value) {
  const url = new URL(value);
  url.hash = "";
  url.search = "";
  return url.toString();
}

export function classifyStatus(status) {
  if ((status >= 200 && status < 400) || ACCEPTED_HTTP_STATUSES.has(status)) {
    return { kind: "success", detail: `HTTP ${status}` };
  }
  if (status >= 500 || TRANSIENT_HTTP_STATUSES.has(status)) {
    return { kind: "transient", detail: `HTTP ${status}` };
  }
  return { kind: "permanent", detail: `HTTP ${status}` };
}

function errorDetail(error) {
  if (!(error instanceof Error)) return "request failed";
  const causeCode = error.cause && typeof error.cause === "object" && "code" in error.cause
    ? String(error.cause.code)
    : null;
  return causeCode ? `${error.name} (${causeCode})` : error.name;
}

export async function checkExternalLink({
  url,
  sources,
  policy,
  request,
  sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds)),
  strictTransient = false,
  critical = false
}) {
  let last = { kind: "transient", detail: "request failed" };
  let attemptsMade = 0;

  for (let attempt = 1; attempt <= policy.attempts; attempt += 1) {
    attemptsMade = attempt;
    try {
      let response = await request(url, "HEAD");
      if (response.status === 405 || response.status === 501) response = await request(url, "GET");
      last = classifyStatus(response.status);
      if (last.kind === "success") return { decision: "pass", kind: last.kind };
      if (last.kind === "permanent") break;
    } catch (error) {
      last = { kind: "transient", detail: errorDetail(error) };
    }

    if (attempt < policy.attempts && policy.backoffMs > 0) {
      await sleep(policy.backoffMs * attempt);
    }
  }

  const decision = last.kind === "permanent" || strictTransient || critical ? "fail" : "warn";
  return {
    decision,
    kind: last.kind,
    message: `${sources.join(", ")}: ${redactUrl(url)} (${last.detail} after ${attemptsMade} ${attemptsMade === 1 ? "attempt" : "attempts"}; ${decision})`
  };
}
