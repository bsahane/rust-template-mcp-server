# Client examples

These are the Python template's clients, unchanged. They work with this server because it speaks the same protocol and offers the same tools.

Start the server with `make local`, then:

```bash
uv run --with fastmcp --with requests examples/fastmcp_client.py
```

| File | Shows |
|---|---|
| `fastmcp_client.py` | Connecting, listing the tools and calling each one |
| `langgraph_client.py` | A LangGraph agent that uses the tools; needs `GEMINI_API_KEY` |

Both connect to `http://localhost:5001`. Edit the URL in the file to use another server.
