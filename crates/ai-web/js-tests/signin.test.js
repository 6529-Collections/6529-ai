// @ts-check
// Tests for how the page signs its requests in (api.js) and reads a sign-in
// link's token (key.js). Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import { signInHeaders } from "../static/api.js";
import { linkToken } from "../static/key.js";

const SESSION = { csrf: "c".repeat(64), id: "a".repeat(64) };
const NONE = { csrf: null, id: "" };

test("the management API gets the session, never the app key", () => {
  assert.deepEqual(signInHeaders("/ai/v1/keys", "GET", "6529ai_key", SESSION), { Authorization: `Session ${"a".repeat(64)}` });
  assert.deepEqual(signInHeaders("/ai/v1/keys", "GET", "6529ai_key", NONE), {});
});

test("the model API gets the app key when there is one, else the session", () => {
  assert.deepEqual(signInHeaders("/v1/models", "GET", "6529ai_key", SESSION), { Authorization: "Bearer 6529ai_key" });
  assert.deepEqual(signInHeaders("/v1/models", "GET", "", SESSION), { Authorization: `Session ${"a".repeat(64)}` });
  assert.deepEqual(signInHeaders("/v1/models", "GET", "", NONE), {});
});

test("a change carries the session's CSRF token, a read doesn't", () => {
  const post = signInHeaders("/ai/v1/keys", "post", "", SESSION);
  assert.equal(post["X-CSRF-Token"], "c".repeat(64));
  assert.equal(post.Authorization, `Session ${"a".repeat(64)}`);
  for (const method of ["GET", "HEAD", "get"]) {
    assert.equal(signInHeaders("/ai/v1/keys", method, "", SESSION)["X-CSRF-Token"], undefined, method);
  }
  assert.deepEqual(signInHeaders("/ai/v1/session/login", "POST", "", NONE), {}, "the sign-in itself carries nothing");
});

test("a sign-in link's token is 64 hex digits after #signin=", () => {
  const token = "0123456789abcdef".repeat(4);
  assert.equal(linkToken(`#signin=${token}`), token);
  for (const hash of ["", "#chat", "#signin=", `#signin=${token}0`, `#signin=${token.slice(1)}`, `#signin=${token}&x=1`, `#signin=${token.toUpperCase()}`, `#signin=${"g".repeat(64)}`]) {
    assert.equal(linkToken(hash), null, hash);
  }
});
