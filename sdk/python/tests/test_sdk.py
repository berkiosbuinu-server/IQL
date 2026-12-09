import json
import unittest

from iql_sdk import IQLClient, IQLProtocolError, decode_response, encode_request


class ProtocolTests(unittest.TestCase):
    def test_encode_request_is_newline_delimited(self):
        frame = encode_request("intent.get", {"id": "i-1"}, request_id="r1")
        self.assertTrue(frame.endswith(b"\n"))
        value = json.loads(frame)
        self.assertEqual(value["protocol"], "IQLP/1")
        self.assertEqual(value["payload"]["id"], "i-1")

    def test_rejects_missing_response_error(self):
        with self.assertRaises(IQLProtocolError):
            decode_response(
                b'{"protocol":"IQLP/1","type":"response","request_id":"r1","ok":false}'
            )

    def test_client_correlates_request_id(self):
        def transport(frame):
            request = json.loads(frame)
            return json.dumps({
                "protocol": "IQLP/1",
                "type": "response",
                "request_id": request["request_id"],
                "ok": True,
                "result": {"count": 3},
            })
        self.assertEqual(IQLClient(transport).request("intent.count"), {"count": 3})


if __name__ == "__main__":
    unittest.main()
