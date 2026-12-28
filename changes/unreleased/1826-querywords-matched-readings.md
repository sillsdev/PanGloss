- `queryWords` with `includeAnalyses` says which readings of a `used` word matched the query, as `matched`
  (indices into `analyses`) (#1826)
  - Neither `wordTimeoutMs` nor `maxWork` any longer stops a request before its first word is settled, so resending the rest makes
    progress (#1827)
