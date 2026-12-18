#!/usr/bin/env python3
"""Localhost fake Responses API for the ACP acceptance scenarios (no real model)."""

import argparse
import json
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def user_text(request):
    text, tool_output = "", None
    for item in request.get("input", []):
        if item.get("type") == "message" and item.get("role") == "user":
            text = " ".join(c.get("text", "") for c in item.get("content", []))
            tool_output = None
        elif item.get("type") == "function_call_output":
            tool_output = item.get("output")
    return text, tool_output


def find_tool(tools, needle, namespace=""):
    for tool in tools or []:
        if tool.get("type") == "namespace":
            found = find_tool(tool.get("tools"), needle, tool.get("name", ""))
            if found:
                return found
        elif needle in tool.get("name", "") or needle in namespace:
            return namespace, tool["name"]
    return None


def sse(event):
    return f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode()


class Handler(BaseHTTPRequestHandler):
    log_path: Path

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        text, tool_output = user_text(body)
        with self.log_path.open("a") as log:
            log.write(json.dumps({"model": body.get("model"), "text": text,
                                  "toolOutput": tool_output,
                                  "developer": [" ".join(c.get("text", "") for c in i.get("content", []))
                                                for i in body.get("input", [])
                                                if i.get("type") == "message" and i.get("role") == "developer"]}) + "\n")
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        write = lambda e: (self.wfile.write(sse(e)), self.wfile.flush())
        try:
            write({"type": "response.created", "response": {"id": "r1"}})
            if "ACP_HOLD" in text and tool_output is None:
                write({"type": "response.output_item.added", "item": {
                    "type": "message", "role": "assistant", "id": "m1", "content": []}})
                for _ in range(400):
                    write({"type": "response.output_text.delta", "delta": "holding "})
                    time.sleep(0.25)
            if "ACP_CALL_MCP" in text and tool_output is None:
                found = find_tool(body.get("tools"), "echo")
                if not found:
                    reply = "NO_MCP_TOOL_VISIBLE"
                else:
                    item = {"type": "function_call", "call_id": "call-mcp-1", "name": found[1],
                            "arguments": json.dumps({"text": "hello-mcp"})}
                    if found[0]:
                        item["namespace"] = found[0]
                    write({"type": "response.output_item.done", "item": item})
                    write({"type": "response.completed", "response": {"id": "r1", "usage": {
                        "input_tokens": 5, "output_tokens": 1, "total_tokens": 6}}})
                    return
            else:
                reply = f"fake-reply model={body.get('model')} tool={tool_output}"
            write({"type": "response.output_item.added", "item": {
                "type": "message", "role": "assistant", "id": "m1", "content": []}})
            write({"type": "response.output_text.delta", "delta": reply})
            write({"type": "response.output_item.done", "item": {
                "type": "message", "role": "assistant", "id": "m1",
                "content": [{"type": "output_text", "text": reply}]}})
            write({"type": "response.completed", "response": {"id": "r1", "usage": {
                "input_tokens": 12, "output_tokens": 3, "total_tokens": 15}}})
        except (BrokenPipeError, ConnectionResetError):
            return

    def log_message(self, *args):
        pass


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port-file", type=Path, required=True)
    parser.add_argument("--log", type=Path, required=True)
    args = parser.parse_args()
    Handler.log_path = args.log
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    args.port_file.write_text(str(server.server_address[1]))
    server.serve_forever()


if __name__ == "__main__":
    main()
