import catalog from '../../resources/console-rpc.json';

// The node manager uses the same names to resolve dotted commands.
export const rpcMethods = [
  ...Object.keys(catalog.properties),
  ...Object.keys(catalog.methods).map(name => name + '()'),
  ...new Set([...Object.values(catalog.properties), ...Object.values(catalog.methods)].sort()),
];
