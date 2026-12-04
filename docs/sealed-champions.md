# Sealed champions on the validators

None of this is built: it needs the chain and new work in the
validator.

A sealed champion keeps its work encrypted. A committee of validators
drawn for it holds its key, its memory key and its other secrets in
shares, so no whole key exists anywhere. The committee checks each act
only against the typed rules of the transaction that created the
champion, and runs no model. 6529 AI providers run the champion's wakes
and re-score its answers.

[specification.md](specification.md) describes it, in section 13:
- 13.1: open and sealed champions, and who sees a sealed champion's work;
- 13.3: the typed rules a committee checks;
- 13.4: a wake step by step, what the committee checks before it signs,
  and what one runner can still do;
- 13.16: committees, their sizes and odds, what happens when members
  leave, the load on validators, and what the validator needs to build;
- 13.17: what a freeze does to a sealed champion and its committee;
- Appendix A.6: seven champions, tested against the design.
