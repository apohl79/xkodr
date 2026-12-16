"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const {
  parseSessionURL,
  sessionArgument,
  sessionFromArguments,
  sessionLaunchDecision,
} = require("../src/session-deep-link");

test("parses a session URL and rejects other protocol routes", () => {
  assert.equal(parseSessionURL("xkodr://session/thread-123"), "thread-123");
  assert.equal(parseSessionURL("xkodr://session/thread%2D123"), "thread-123");
  assert.equal(parseSessionURL("https://session/thread-123"), null);
  assert.equal(parseSessionURL("xkodr://other/thread-123"), null);
  assert.equal(parseSessionURL("xkodr://session/"), null);
  assert.equal(parseSessionURL("xkodr://session/thread-123?host=remote"), null);
  assert.equal(parseSessionURL("xkodr://session/thread-123/extra"), null);
  assert.equal(parseSessionURL(`xkodr://session/${"x".repeat(129)}`), null);
});

test("parses explicit session arguments and links from launch arguments", () => {
  assert.equal(
    sessionArgument(["xkodr-desktop", "--open-session", "thread-123"]),
    "thread-123",
  );
  assert.equal(sessionArgument(["--open-session", ""]), null);
  assert.equal(sessionArgument(["--open-session", "x".repeat(129)]), null);
  assert.equal(
    sessionFromArguments(["xkodr://session/thread-123"]),
    "thread-123",
  );
  assert.equal(
    sessionFromArguments(["xkodr-desktop", "--open-session", "thread-456"]),
    "thread-456",
  );
  assert.equal(
    sessionFromArguments([
      "xkodr://session/thread-123",
      "--open-session",
      "thread-456",
    ]),
    "thread-456",
  );
});

test("reports when a valid session has no local host route", () => {
  assert.deepEqual(
    sessionLaunchDecision("thread-123", { appReady: true, localHost: null }),
    {
      kind: "error",
      message:
        "The local Host GUI is unavailable. Start the local host and try again.",
    },
  );
  assert.deepEqual(
    sessionLaunchDecision("thread-123", {
      appReady: true,
      localHost: { url: "http://127.0.0.1:8000/" },
    }),
    {
      kind: "open",
      host: "http://127.0.0.1:8000/",
      sessionId: "thread-123",
    },
  );
});

test("queues a valid session before checking for the local host", () => {
  assert.deepEqual(
    sessionLaunchDecision("thread-123", { appReady: false, localHost: null }),
    {
      kind: "queue",
      threadId: "thread-123",
    },
  );
});
