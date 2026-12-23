# Rex's API

Ask the pinned Rex itself. In the dev shell, start a throwaway server with `dev rex`, then:

- `dev rex cli api list`: every method
- `dev rex cli api describe METHOD`: its schemas and examples
- `dev rex cli api call block_creator.list '{}'`: block types and their flavors
- `curl -s --unix-socket target/dev-rex/server.sock http://rex/llms.txt`: the full guide, events included
