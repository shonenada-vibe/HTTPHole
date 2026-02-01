# HTTPHole

A terminal UI application for inspecting and responding to HTTP requests in real-time.

## Features

- **HTTP Server**: Starts a local HTTP server on a configurable port
- **Request Inspection**: View incoming requests with method, path, headers, and body
- **Manual Responses**: Respond to pending requests with custom response bodies
- **Save Requests**: Export request details to local files

## Installation

```bash
cargo build --release
```

## Usage

```bash
cargo run
```

On startup, enter the port number (default: 1234) and press Enter.

## Keyboard Shortcuts

| Key | Action |
|-----|--------|
| `↑` / `k` | Previous request |
| `↓` / `j` | Next request |
| `Enter` | Open response modal (for pending requests) |
| `Enter` (in modal) | Send response |
| `Ctrl+S` | Save current request to file |
| `Ctrl+C` / `q` | Quit |
| `Esc` | Cancel modal |

## UI Layout

- **Left Panel**: List of requests showing method and path (● indicates pending response)
- **Right Panel**: Request details including timestamp, headers, and body

## Example

```bash
# Start HTTPHole
cargo run

# In another terminal, send a request
curl -X POST http://localhost:1234/api/test -d '{"hello": "world"}'
```

The request will appear in the UI. Select it and press Enter to send a custom response.
