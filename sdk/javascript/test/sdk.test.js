import test from "node:test";
import assert from "node:assert/strict";
import { IQLClient, IQLProtocolError, decodeResponse, encodeRequest } from "../src/index.js";

test("encodes an IQLP/1 newline frame", () => {
  const frame = encodeRequest("intent.get", { id: "i-1" }, "r1");
  assert.equal(new TextDecoder().decode(frame).endsWith("\n"), true);
});

test("rejects inconsistent error response", () => {
  assert.throws(() => decodeResponse(JSON.stringify({
    protocol: "IQLP/1", type: "response", request_id: "r1", ok: false
  })), IQLProtocolError);
});

test("client correlates response request id", async () => {
  const client = new IQLClient(async (frame) => {
    const request = JSON.parse(new TextDecoder().decode(frame));
    return JSON.stringify({
      protocol: "IQLP/1", type: "response",
      request_id: request.request_id, ok: true, result: { total: 4 }
    });
  });
  assert.deepEqual(await client.request("intent.count"), { total: 4 });
});
