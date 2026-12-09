import { decodeResponse, encodeRequest, IQLProtocolError, PROTOCOL_VERSION, MAX_FRAME_BYTES } from "./protocol.js";

export { decodeResponse, encodeRequest, IQLProtocolError, PROTOCOL_VERSION, MAX_FRAME_BYTES };

export class IQLRemoteError extends Error {
  constructor(code, message) {
    super(`${code}: ${message}`);
    this.name = "IQLRemoteError";
    this.code = code;
  }
}

export class IQLTransportError extends Error {
  constructor(message, cause) {
    super(message, { cause });
    this.name = "IQLTransportError";
  }
}

/**
 * Transport-agnostic IQLP client. transport(frame) must return a response
 * frame (Uint8Array, ArrayBuffer or string), synchronously or as a Promise.
 */
export class IQLClient {
  #transport;
  #counter = 0;

  constructor(transport) {
    if (typeof transport !== "function") {
      throw new TypeError("transport must be a function");
    }
    this.#transport = transport;
  }

  async request(operation, payload = {}) {
    const requestId = `js-${++this.#counter}`;
    const frame = encodeRequest(operation, payload, requestId);
    let raw;
    try {
      raw = await this.#transport(frame);
    } catch (error) {
      throw new IQLTransportError(`IQL transport failed: ${error.message}`, error);
    }
    const response = decodeResponse(raw);
    if (response.request_id !== requestId) {
      throw new IQLProtocolError("response request_id does not match request");
    }
    if (!response.ok) {
      throw new IQLRemoteError(
        String(response.error.code ?? "remote_error"),
        String(response.error.message ?? "IQL request failed")
      );
    }
    return response.result;
  }
}
