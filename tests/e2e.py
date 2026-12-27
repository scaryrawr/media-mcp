"""Executable tool-registration contracts, ported from the original e2e suite.

Run: python3 tests/e2e.py --server build/media-mcp
Each test uses a cleared environment, isolated working directory, and the
same legacy MCP handshake and expected tool names. No backend is contacted.
"""

import argparse
from pathlib import Path
import tempfile
import unittest

from blood_interop import Session


SERVER = None
TIMEOUT = 20


class ToolRegistration(unittest.TestCase):
    def tool_names(self, configured):
        with tempfile.TemporaryDirectory(prefix="media-mcp-e2e-") as cwd:
            session = Session(cwd, {"BASE_URL": "http://127.0.0.1:9/v1", **configured}, binary=SERVER)
            try:
                response = session.receive(session.send("initialize", {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "media-mcp-e2e", "version": "0.0.0"},
                }), timeout=TIMEOUT)
                self.assertNotIn("error", response, f"initialize failed: {response}")
                session.send("notifications/initialized", request=False)
                response = session.receive(session.send("tools/list", {}), timeout=TIMEOUT)
                self.assertNotIn("error", response, f"tools/list failed: {response}")
                tools = response["result"]["tools"]
                self.assertIsInstance(tools, list)
                names = [tool["name"] for tool in tools]
                for name in names:
                    self.assertIsInstance(name, str)
                return sorted(names)
            finally:
                session.close()

    def test_image_model_configured_registers_both_image_tools(self):
        self.assertEqual(self.tool_names({"IMAGE_MODEL": "test-model"}), ["edit_image", "generate_image"])

    def test_missing_image_model_registers_no_tools(self):
        self.assertEqual(self.tool_names({}), [])

    def test_blank_image_model_registers_no_tools(self):
        self.assertEqual(self.tool_names({"IMAGE_MODEL": "  "}), [])

    def test_tts_model_configured_registers_the_speech_tool(self):
        self.assertEqual(self.tool_names({"TTS_MODEL": "test-tts-model"}), ["generate_speech"])

    def test_stt_model_configured_registers_the_transcription_tool(self):
        self.assertEqual(self.tool_names({"STT_MODEL": "test-stt-model"}), ["transcribe_audio"])

    def test_svg_model_configured_registers_the_svg_tool(self):
        self.assertEqual(self.tool_names({"SVG_MODEL": "Unlimited-SVG"}), ["image_to_svg"])

    def test_missing_svg_model_registers_no_svg_tools(self):
        self.assertEqual(self.tool_names({}), [])

    def test_blank_svg_model_registers_no_svg_tools(self):
        self.assertEqual(self.tool_names({"SVG_MODEL": "  "}), [])

    def test_all_models_configured_registers_every_tool(self):
        names = self.tool_names({"IMAGE_MODEL": "test-model", "TTS_MODEL": "test-tts-model",
                                 "STT_MODEL": "test-stt-model", "SVG_MODEL": "Unlimited-SVG"})
        self.assertEqual(names, ["edit_image", "generate_image", "generate_speech", "image_to_svg", "transcribe_audio"])

    def test_blank_tts_model_registers_no_tts_tools(self):
        self.assertEqual(self.tool_names({"IMAGE_MODEL": "test-model", "TTS_MODEL": "  "}), ["edit_image", "generate_image"])

    def test_blank_stt_model_registers_no_stt_tools(self):
        self.assertEqual(self.tool_names({"IMAGE_MODEL": "test-model", "STT_MODEL": "  "}), ["edit_image", "generate_image"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--server", type=Path, required=True)
    args, remaining = parser.parse_known_args()
    SERVER = args.server.resolve(strict=True)
    unittest.main(argv=[__file__, *remaining], verbosity=2)
