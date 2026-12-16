"use strict";

const SESSION_ID_LIMIT = 128;

function validSessionId(value) {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= SESSION_ID_LIMIT
  );
}

function parseSessionURL(value) {
  if (typeof value !== "string") return null;
  try {
    const url = new URL(value);
    if (
      url.protocol !== "xkodr:" ||
      url.hostname !== "session" ||
      url.search ||
      url.hash
    )
      return null;
    const match = url.pathname.match(/^\/([^/]+)$/);
    if (!match) return null;
    const threadId = decodeURIComponent(match[1]);
    return validSessionId(threadId) ? threadId : null;
  } catch {
    return null;
  }
}

function sessionArgument(args) {
  if (!Array.isArray(args)) return null;
  const index = args.indexOf("--open-session");
  if (index < 0 || !validSessionId(args[index + 1])) return null;
  return args[index + 1];
}

function sessionFromArguments(args) {
  const explicit = sessionArgument(args);
  if (explicit) return explicit;
  for (const arg of args || []) {
    const threadId = parseSessionURL(arg);
    if (threadId) return threadId;
  }
  return null;
}

function sessionLaunchDecision(threadId, { appReady, localHost }) {
  if (!validSessionId(threadId)) return { kind: "ignore" };
  if (!appReady) return { kind: "queue", threadId };
  if (!localHost)
    return {
      kind: "error",
      message:
        "The local Host GUI is unavailable. Start the local host and try again.",
    };
  return { kind: "open", host: localHost.url, sessionId: threadId };
}

module.exports = {
  parseSessionURL,
  sessionArgument,
  sessionFromArguments,
  sessionLaunchDecision,
  validSessionId,
};
