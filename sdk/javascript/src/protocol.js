export const PROTOCOL_VERSION = "IQLP/1";
export const MAX_FRAME_BYTES = 1024 * 1024;
export const MAX_REQUEST_ID_BYTES = 128;
export const MAX_OPERATION_BYTES = 128;

export class IQLProtocolError extends Error {
  constructor(message) {
    super(message);
    this.name = "IQLProtocolError";
  }
}

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { fatal: true });

function byteLength(value) {
  return encoder.encode(value).byteLength;
}

export function encodeRequest(operation, payload = {}, requestId) {
  if (typeof requestId !== "string" || !requestId.trim()) {
    throw new IQLProtocolError("request_id is required");
  }
  if (byteLength(requestId) > MAX_REQUEST_ID_BYTES) {
    throw new IQLProtocolError("request_id exceeds protocol limit");
  }
  if (typeof operation !== "string" || !operation.trim()) {
    throw new IQLProtocolError("operation is required");
  }
  if (byteLength(operation) > MAX_OPERATION_BYTES) {
    throw new IQLProtocolError("operation exceeds protocol limit");
  }
  if (payload === null || typeof payload !== "object" || Array.isArray(payload)) {
    throw new IQLProtocolError("payload must be an object");
  }
  let json;
  try {
    json = JSON.stringify({
      protocol: PROTOCOL_VERSION,
      type: "request",
      request_id: requestId,
      operation,
      payload
    });
  } catch (error) {
    throw new IQLProtocolError(`cannot encode request: ${error.message}`);
  }
  const frame = encoder.encode(`${json}\n`);
  if (frame.byteLength > MAX_FRAME_BYTES) {
    throw new IQLProtocolError("frame exceeds protocol limit");
  }
  return frame;
}

export function decodeResponse(frame) {
  let bytes;
  if (typeof frame === "string") bytes = encoder.encode(frame);
  else if (frame instanceof Uint8Array) bytes = frame;
  else if (frame instanceof ArrayBuffer) bytes = new Uint8Array(frame);
  else throw new IQLProtocolError("frame must be text or bytes");
  if (bytes.byteLength > MAX_FRAME_BYTES) {
    throw new IQLProtocolError("frame exceeds protocol limit");
  }
  let source;
  try {
    source = decoder.decode(bytes).replace(/[\r\n]+$/, "");
  } catch (error) {
    throw new IQLProtocolError(`invalid UTF-8 response: ${error.message}`);
  }
  let value;
  try {
    value = JSON.parse(source);
  } catch (error) {
    throw new IQLProtocolError(`invalid response JSON: ${error.message}`);
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new IQLProtocolError("response envelope must be an object");
  }
  if (value.protocol !== PROTOCOL_VERSION || value.type !== "response") {
    throw new IQLProtocolError("invalid response protocol or type");
  }
  if (typeof value.request_id !== "string" || !value.request_id.trim()) {
    throw new IQLProtocolError("response request_id is required");
  }
  if (typeof value.ok !== "boolean") {
    throw new IQLProtocolError("response ok must be boolean");
  }
  if (value.ok && value.error != null) {
    throw new IQLProtocolError("successful response cannot contain an error");
  }
  if (!value.ok && (!value.error || typeof value.error !== "object")) {
    throw new IQLProtocolError("failed response must contain an error object");
  }
  return value;
}
