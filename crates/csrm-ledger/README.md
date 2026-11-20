# csrm-ledger

The account ledger of csrm (Storage Resource Management). It knows nothing about RADAR, buckets or providers: an
**account** has **dimensions** (stored bytes, transfer, call classes), each with a hard `limit`, a provable
`reserve` (so `ceiling = limit - reserve`) and an optional billing window (UTC day or month). Exactly one
**holder** writes to an account; everybody else reads `balance`.

```text
reserve(account, holder, key, amounts, priority, now, ttl)  -> Granted{id, expires_at}
                                                             | NeedsEviction{short_by, plan}
                                                             | Refused{OverCallWindow | AdmissionClosed | LargerThanBox}
commit(id, actual <= reserved)       release(id)
reconcile(account, observed)         -> Ok | Mismatch{delta}   (a mismatch closes admission)
balance(account)                     -> {limit, ceiling, committed, reserved} per dimension
```

Never passed, even by one unit: a grant needs `committed + reserved + amount <= ceiling <= limit`.
The whole state serialises (`serde`) so a caller can persist a snapshot; time is always passed in.
