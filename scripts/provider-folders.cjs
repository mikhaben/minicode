module.exports = {
  path: /(?:^|[/\\])\.(?:(?:claude|codex|gemini|opencode)(?:[./\\]|$)|pi[/\\]agent(?:[/\\]|$)|(?:local[/\\]share|config)[/\\]opencode(?:[/\\]|$))/,
  message: 'Provider CLI data belongs to the daemon. Use its account or provider methods instead of opening the CLI folder.',
};
