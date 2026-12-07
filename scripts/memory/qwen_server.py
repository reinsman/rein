#!/usr/bin/env python3
"""Expose the local Qwen weights to the Docker OpenViking server."""
import argparse
import json
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

import torch
from transformers import AutoModel, AutoModelForCausalLM, AutoTokenizer

EMBEDDING = "Qwen3-Embedding-0.6B"
RERANKER = "Qwen3-Reranker-0.6B"
INSTRUCTION = "Given a knowledge retrieval query, retrieve relevant documents that answer it"
PREFIX = '<|im_start|>system\nJudge whether the Document meets the requirements based on the Query and the Instruct provided. Note that the answer can only be "yes" or "no".<|im_end|>\n<|im_start|>user\n'
SUFFIX = "<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n"


class Models:
    def __init__(self, directory, device):
        self.device = device
        dtype = torch.float16 if device == "mps" else torch.float32
        self.embed_tokenizer = AutoTokenizer.from_pretrained(directory / EMBEDDING, padding_side="left", local_files_only=True)
        self.embed_model = AutoModel.from_pretrained(directory / EMBEDDING, torch_dtype=dtype, local_files_only=True).to(device).eval()
        self.rank_tokenizer = AutoTokenizer.from_pretrained(directory / RERANKER, padding_side="left", local_files_only=True)
        self.rank_model = AutoModelForCausalLM.from_pretrained(directory / RERANKER, torch_dtype=dtype, local_files_only=True).to(device).eval()
        self.prefix = self.rank_tokenizer.encode(PREFIX, add_special_tokens=False)
        self.suffix = self.rank_tokenizer.encode(SUFFIX, add_special_tokens=False)
        tokens = self.rank_tokenizer.convert_tokens_to_ids(["no", "yes"])
        # Only the yes/no logits at the final position are needed.
        self.rank_weights = self.rank_model.get_output_embeddings().weight[tokens]

    @torch.inference_mode()
    def embeddings(self, body):
        values = body["input"]
        values = [values] if isinstance(values, str) else values
        if not isinstance(values, list) or not values or not all(isinstance(value, str) for value in values):
            raise ValueError("input must contain text")
        data, usage = [], 0
        for offset in range(0, len(values), 8):
            batch = self.embed_tokenizer(values[offset:offset + 8], padding=True, truncation=True, max_length=2048, return_tensors="pt").to(self.device)
            hidden = self.embed_model(**batch, use_cache=False).last_hidden_state[:, -1]
            vectors = torch.nn.functional.normalize(hidden.float(), dim=1).tolist()
            usage += int(batch.attention_mask.sum())
            data.extend({"object": "embedding", "index": offset + index, "embedding": vector} for index, vector in enumerate(vectors))
        return {"object": "list", "model": EMBEDDING, "data": data, "usage": {"prompt_tokens": usage, "total_tokens": usage}}

    @torch.inference_mode()
    def rerank(self, body):
        query = body["query"]
        documents = body["documents"]
        if not isinstance(documents, list):
            raise ValueError("documents must be a list")
        documents = [item if isinstance(item, str) else item["text"] for item in documents]
        if not isinstance(query, str) or not documents or not all(isinstance(doc, str) for doc in documents):
            raise ValueError("query and documents must contain text")
        prefix = f"Instruct: {INSTRUCTION}\nQuery:"
        query = query.removeprefix(prefix).strip()
        scores = []
        for offset in range(0, len(documents), 8):
            texts = [f"<Instruct>: {INSTRUCTION}\n<Query>: {query}\n<Document>: {doc}" for doc in documents[offset:offset + 8]]
            pairs = self.rank_tokenizer(texts, add_special_tokens=False, truncation=True, max_length=1536 - len(self.prefix) - len(self.suffix))["input_ids"]
            batch = self.rank_tokenizer.pad({"input_ids": [self.prefix + pair + self.suffix for pair in pairs]}, padding=True, return_tensors="pt").to(self.device)
            hidden = self.rank_model.model(**batch, use_cache=False).last_hidden_state[:, -1]
            logits = torch.nn.functional.linear(hidden, self.rank_weights)
            scores.extend(logits.float().softmax(dim=-1)[:, 1].tolist())
        results = [{"index": index, "relevance_score": score} for index, score in enumerate(scores)]
        results.sort(key=lambda item: item["relevance_score"], reverse=True)
        return {"model": RERANKER, "results": results[:int(body.get("top_n", len(results)))]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--models", type=Path, default=Path.home() / "model")
    parser.add_argument("--port", type=int, default=1934)
    parser.add_argument("--device", choices=("cpu", "mps"), default="mps" if torch.backends.mps.is_available() else "cpu")
    args = parser.parse_args()
    models = Models(args.models, args.device)
    assert models.embed_model.config.hidden_size == 1024
    handlers = {"/v1/embeddings": models.embeddings, "/v1/rerank": models.rerank}

    class Handler(BaseHTTPRequestHandler):
        def reply(self, status, value):
            data = json.dumps(value, allow_nan=False).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            try:
                self.wfile.write(data)
            except (BrokenPipeError, ConnectionResetError):
                pass

        def do_GET(self):
            if self.path == "/health":
                self.reply(200, {"status": "ok"})
            else:
                self.reply(404, {"error": "unknown route"})

        def do_POST(self):
            if self.path not in handlers:
                self.reply(404, {"error": "unknown route"})
                return
            try:
                if self.headers.get_content_type() != "application/json":
                    raise ValueError("JSON is required")
                length = int(self.headers.get("Content-Length", 0))
                if not 0 < length <= 2 * 1024 * 1024:
                    raise ValueError("invalid request length")
                result = handlers[self.path](json.loads(self.rfile.read(length)))
                self.reply(200, result)
            except (ValueError, TypeError, KeyError):
                self.reply(400, {"error": "invalid model request"})
            except RuntimeError as error:
                print(f"Qwen inference failed: {type(error).__name__}", flush=True)
                self.reply(503, {"error": "inference failed"})

        def log_message(self, format, *args):
            pass

    print(f"Rein Qwen models ready on 127.0.0.1:{args.port} ({args.device})", flush=True)
    HTTPServer(("127.0.0.1", args.port), Handler).serve_forever()


if __name__ == "__main__":
    main()
