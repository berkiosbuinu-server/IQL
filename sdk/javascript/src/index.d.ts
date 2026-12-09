export type IQLPayload = Record<string, unknown>;
export type IQLResponse = {
  protocol: "IQLP/1";
  type: "response";
  request_id: string;
  ok: boolean;
  result?: unknown;
  error?: { code: string; message: string };
};
export type IQLTransport = (frame: Uint8Array) =>
  Uint8Array | ArrayBuffer | string | Promise<Uint8Array | ArrayBuffer | string>;

export declare const PROTOCOL_VERSION: "IQLP/1";
export declare const MAX_FRAME_BYTES: number;
export declare class IQLProtocolError extends Error {}
export declare class IQLRemoteError extends Error { code: string; }
export declare class IQLTransportError extends Error {}
export declare function encodeRequest(operation: string, payload: IQLPayload, requestId: string): Uint8Array;
export declare function decodeResponse(frame: Uint8Array | ArrayBuffer | string): IQLResponse;
export declare class IQLClient {
  constructor(transport: IQLTransport);
  request<T = unknown>(operation: string, payload?: IQLPayload): Promise<T>;
}
