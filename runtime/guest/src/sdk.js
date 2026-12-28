(() => {
  const { parse, stringify } = JSON;
  const finite = Number.isFinite;
  function json(_key, value) {
    const type = typeof value;
    if (type === "undefined" || type === "function" || type === "symbol" ||
        (type === "number" && !finite(value))) {
      throw new TypeError("Invalid JSON value");
    }
    return value;
  }

  return async (handler, input, rpc) => {
    async function call(call, ...args) {
      const reply = parse(rpc(stringify({ call, args }, json)));
      if ("error" in reply) throw new Error(reply.error);
      return reply.result;
    }

    const ctx = {
      store: alias => ({
        get: id => call("store.get", alias, id),
        find: filter => call("store.find", alias, filter),
        listObjects: options => call("store.listObjects", alias, options),
        readObject: options => call("store.readObject", alias, options),
        create: record => call("store.create", alias, record),
        update: record => call("store.update", alias, record),
        delete: record => call("store.delete", alias, record),
      }),
      events: { emit: (name, data) => call("events.emit", name, data) },
      mcp: alias => ({ callTool: params => call("mcp.callTool", alias, params) }),
      intents: { create: def => call("intents.create", def) },
    };
    return stringify(await handler(ctx, parse(input)), json);
  };
})()
