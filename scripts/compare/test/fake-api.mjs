// Stands in for the model's service, so that the real Claude Code can be tested without one.
import { createServer } from "node:http";

/// `script(n, body)` gives the content blocks of the nth answer: strings, {name, input} for a tool, or
/// REFUSED for the model's safeguard, CUT for an answer that reached its limit, or
/// {thinking} for that many steps of 1,000 tokens that aren't shown, as the service sends them.
export const REFUSED = { refused: true };
export const CUT = { cut: true };

export async function fakeApi(script, { model, usage = { input_tokens: 1000, output_tokens: 1, cache_read_input_tokens: 0, cache_creation_input_tokens: 0 } } = {}) {
  const requests = [];
  const server = createServer((req, res) => {
    let text = "";
    req.on("data", (d) => (text += d));
    req.on("end", async () => {
      if (req.method !== "POST" || !req.url.startsWith("/v1/messages")) return res.writeHead(404).end("{}");
      if (req.url.includes("count_tokens")) return res.writeHead(200, { "content-type": "application/json" }).end('{"input_tokens":1000}');
      const body = JSON.parse(text);
      requests.push(body);
      const blocks = await script(requests.length, body);
      const refused = blocks.includes(REFUSED);
      const tool = blocks.some((b) => b.name);
      res.writeHead(200, { "content-type": "text/event-stream" });
      const send = (o) => res.write(`event: ${o.type}\ndata: ${JSON.stringify(o)}\n\n`);
      send({ type: "message_start", message: { id: `msg_${requests.length}`, type: "message", role: "assistant", model: model ?? body.model, content: [], stop_reason: null, usage: typeof usage === "function" ? usage(requests.length) : usage } });
      for (const [index, b] of blocks.filter((b) => b !== REFUSED && b !== CUT).entries()) {
        if (b.thinking) {
          send({ type: "content_block_start", index, content_block: { type: "thinking", thinking: "", signature: "" } });
          for (let i = 0; i < b.thinking && !res.destroyed; i++) {
            send({ type: "content_block_delta", index, delta: { type: "thinking_delta", thinking: "", estimated_tokens: 1000 } });
            await new Promise((ok) => setTimeout(ok, 20));
          }
          send({ type: "content_block_delta", index, delta: { type: "signature_delta", signature: "c2lnbmVk" } });
          send({ type: "content_block_stop", index });
          continue;
        }
        const said = typeof b === "string";
        send({ type: "content_block_start", index, content_block: said ? { type: "text", text: "" } : { type: "tool_use", id: `toolu_${requests.length}_${index}`, name: b.name, input: {} } });
        send({ type: "content_block_delta", index, delta: said ? { type: "text_delta", text: b } : { type: "input_json_delta", partial_json: JSON.stringify(b.input) } });
        send({ type: "content_block_stop", index });
      }
      send({ type: "message_delta", delta: { stop_reason: refused ? "refusal" : blocks.includes(CUT) ? "max_tokens" : tool ? "tool_use" : "end_turn", ...(refused && { stop_details: { type: "refusal", category: "cyber", explanation: "A stand-in's refusal." } }) }, usage: { output_tokens: 500 } });
      send({ type: "message_stop" });
      res.end();
    });
  });
  await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
  server.unref();
  return { url: `http://127.0.0.1:${server.address().port}`, requests, close: () => server.close() };
}
