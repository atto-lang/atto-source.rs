// The environment, for `std.env` and for constants such as `define const string host = std.env.read_env("API_HOST");`.
// Options name the variables that a program may read, and without them it may read none. The rules are those of the native
// programs of atto-source.llvm (docs/SOURCE_ENV_V1.md there).
const NAME = /^[A-Za-z_][A-Za-z0-9_]{0,127}$/;
const [PRESENT, ABSENT, DENIED, INVALID_NAME] = [0, 1, 2, 3];

/** Whether this option is about the environment. */
export const isAboutEnvironment = (option) => /^--(allow|deny)-env(=|$)/.test(option);

/** A list takes names, and `APP_*` is every name that starts with `APP_`. Without a list an option means every variable. */
function scopes(options, action) {
  return options.filter((option) => option.startsWith(`--${action}-env`)).flatMap((option) => {
    if (!option.includes('=')) return ['*'];
    const names = option.slice(option.indexOf('=') + 1).split(',');
    if (!names.every((name) => name === '*' || NAME.test(name.replace(/\*$/, '')))) {
      throw new Error(`${option}: an environment permission needs names such as HOME or APP_*, and commas only between them`);
    }
    return names;
  });
}
const matches = (list, name) => list.some((scope) => (scope.endsWith('*') ? name.startsWith(scope.slice(0, -1)) : name === scope));

/** A copy of the allowed variables, so that every read gives the same. Node has already made valid text of their bytes. */
export function environment(options, variables = process.env) {
  const [allow, deny] = ['allow', 'deny'].map((action) => scopes(options, action));
  const allowed = (name) => matches(allow, name) && !matches(deny, name);
  const names = Object.keys(variables).filter((name) => NAME.test(name) && allowed(name));
  const values = new Map(names.map((name) => [name, variables[name]]));
  return {
    state(name) {
      if (!NAME.test(name)) return INVALID_NAME;
      if (!allowed(name)) return DENIED;
      return values.has(name) ? PRESENT : ABSENT;
    },
    text: (name) => values.get(name) ?? '',
  };
}
