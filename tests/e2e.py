"""Executable tool-registration contracts, ported from the original e2e suite.

Run: python3 tests/e2e.py --server build/media-mcp
Each test uses a cleared environment, isolated working directory, and the
same legacy MCP handshake and expected tool names. No backend is contacted.
"""

import argparse
import hashlib
import tempfile
import unittest
from pathlib import Path

from blood_interop import Session

SERVER = None
TIMEOUT = 20
SKILLS_EXTENSION = "io.modelcontextprotocol/skills"
ALL_MODELS = {"IMAGE_MODEL": "test-model", "TTS_MODEL": "test-tts-model",
              "STT_MODEL": "test-stt-model", "SVG_MODEL": "Unlimited-SVG"}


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


class SkillRegistration(unittest.TestCase):
    def modern_session(self, configured, capabilities=None):
        temp = tempfile.TemporaryDirectory(prefix="media-mcp-skills-")
        self.addCleanup(temp.cleanup)
        caps = {"extensions": {SKILLS_EXTENSION: {}}} if capabilities is None else capabilities
        session = Session(temp.name, {"BASE_URL": "http://127.0.0.1:9/v1", **configured}, modern=True,
                          binary=SERVER, capabilities=caps)
        self.addCleanup(session.close)
        discovered = session.request("server/discover", {})
        self.assertNotIn("error", discovered, f"server/discover failed: {discovered}")
        return session, discovered["result"]

    def skill_names(self, configured):
        session, _ = self.modern_session(configured)
        response = session.request("skills/list", {})
        self.assertNotIn("error", response, f"skills/list failed: {response}")
        return sorted(entry["frontmatter"]["name"] for entry in response["result"]["skills"])

    def test_skills_follow_configured_tool_families(self):
        cases = [
            ({}, []),
            ({"IMAGE_MODEL": "test-model"}, ["image-generation"]),
            ({"TTS_MODEL": "test-tts-model"}, ["speech-generation"]),
            ({"STT_MODEL": "test-stt-model"}, ["audio-transcription"]),
            ({"SVG_MODEL": "Unlimited-SVG"}, ["image-to-svg"]),
            ({"IMAGE_MODEL": "test-model", "TTS_MODEL": "  "}, ["image-generation"]),
            ({"IMAGE_MODEL": "test-model", "STT_MODEL": "  "}, ["image-generation"]),
            ({"IMAGE_MODEL": "test-model", "SVG_MODEL": "  "}, ["image-generation"]),
            (ALL_MODELS, ["audio-transcription", "image-generation", "image-to-svg", "speech-generation"]),
        ]
        for configured, expected in cases:
            with self.subTest(configured=configured):
                self.assertEqual(self.skill_names(configured), expected)

    def test_discover_advertises_resources_and_skills_extension(self):
        _, discovered = self.modern_session({"IMAGE_MODEL": "test-model"})
        capabilities = discovered["capabilities"]
        self.assertIn("tools", capabilities)
        self.assertIn("resources", capabilities)
        self.assertEqual(capabilities["extensions"][SKILLS_EXTENSION], {"directoryRead": True})

    def test_skills_require_client_extension_capability(self):
        session, _ = self.modern_session(ALL_MODELS, capabilities={})
        response = session.request("skills/list", {})
        self.assertIn("error", response)
        self.assertEqual(response["error"]["code"], -32021)
        self.assertEqual(response["error"]["data"]["requiredCapabilities"],
                         {"extensions": {SKILLS_EXTENSION: {}}})

    def test_skill_manifests_reads_and_directories(self):
        session, _ = self.modern_session(ALL_MODELS)
        response = session.request("skills/list", {})
        self.assertNotIn("error", response)
        entries = {entry["frontmatter"]["name"]: entry for entry in response["result"]["skills"]}
        self.assertEqual(sorted(entries), ["audio-transcription", "image-generation", "image-to-svg", "speech-generation"])
        expected_tools = {
            "audio-transcription": ["transcribe_audio"],
            "image-generation": ["generate_image", "edit_image"],
            "image-to-svg": ["image_to_svg"],
            "speech-generation": ["generate_speech"],
        }
        for name, tools in expected_tools.items():
            with self.subTest(skill=name):
                entry = entries[name]
                uri = entry["uri"]
                self.assertEqual(uri, f"skill://media-mcp/{name}/SKILL.md")
                self.assertTrue(entry["frontmatter"]["description"].strip())
                manifest = entry["resources"]
                self.assertEqual([item["uri"] for item in manifest], [uri])
                fetched = session.request("skills/get", {"uri": uri})
                self.assertNotIn("error", fetched)
                self.assertEqual(fetched["result"]["skill"], entry)
                read = session.request("resources/read", {"uri": uri})
                self.assertNotIn("error", read)
                content = read["result"]["contents"][0]
                text = content["text"]
                self.assertEqual(content["uri"], uri)
                self.assertEqual(content["mimeType"], "text/markdown")
                self.assertEqual(manifest[0]["size"], len(text.encode("utf-8")))
                self.assertEqual(manifest[0]["digest"], "sha256:" + hashlib.sha256(text.encode("utf-8")).hexdigest())
                for tool in tools:
                    self.assertIn(tool, text)
        directory = session.request("resources/directory/read", {"uri": "skill://media-mcp/image-generation"})
        self.assertNotIn("error", directory)
        self.assertEqual([item["uri"] for item in directory["result"]["resources"]],
                         ["skill://media-mcp/image-generation/SKILL.md"])

    def test_legacy_clients_discover_skills_as_resources(self):
        with tempfile.TemporaryDirectory(prefix="media-mcp-legacy-skills-") as cwd:
            session = Session(cwd, {"BASE_URL": "http://127.0.0.1:9/v1", "IMAGE_MODEL": "test-model",
                                    "TTS_MODEL": "test-tts-model"}, binary=SERVER)
            try:
                response = session.receive(session.send("initialize", {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "media-mcp-skills-e2e", "version": "0.0.0"},
                }), timeout=TIMEOUT)
                self.assertNotIn("error", response, f"initialize failed: {response}")
                capabilities = response["result"]["capabilities"]
                self.assertIn("tools", capabilities)
                self.assertIn("resources", capabilities)
                session.send("notifications/initialized", request=False)
                listed = session.receive(session.send("resources/list", {}), timeout=TIMEOUT)
                self.assertNotIn("error", listed, f"resources/list failed: {listed}")
                resources = {item["uri"]: item for item in listed["result"]["resources"]}
                image_uri = "skill://media-mcp/image-generation/SKILL.md"
                speech_uri = "skill://media-mcp/speech-generation/SKILL.md"
                self.assertEqual(sorted(resources), [image_uri, speech_uri])
                self.assertEqual(resources[image_uri]["name"], "image-generation")
                self.assertEqual(resources[image_uri]["mimeType"], "text/markdown")
                self.assertTrue(resources[image_uri]["description"].strip())
                read = session.receive(session.send("resources/read", {"uri": image_uri}), timeout=TIMEOUT)
                self.assertNotIn("error", read, f"resources/read failed: {read}")
                content = read["result"]["contents"][0]
                self.assertEqual(content["mimeType"], "text/markdown")
                self.assertIn("generate_image", content["text"])
                self.assertIn("edit_image", content["text"])
                extension = session.receive(session.send("skills/list", {}), timeout=TIMEOUT)
                self.assertIn("error", extension)
                self.assertEqual(extension["error"]["code"], -32021)
            finally:
                session.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--server", type=Path, required=True)
    args, remaining = parser.parse_known_args()
    SERVER = args.server.resolve(strict=True)
    unittest.main(argv=[__file__, *remaining], verbosity=2)
