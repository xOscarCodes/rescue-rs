# Scattered checksum records

With [fragment search](fragments.md) enabled, Rescue can try separated allocation units in any order for a damaged PNG chunk, Ogg page, stored gzip block or supported [ZIP member payload](zip-members.md). The record length and CRC must be available. The compressed data in an archive must use STORE or a single stored DEFLATE block for this search.

After the single-jump checks, a record with two or three trailing units can use the whole CRC cache if it covers every possible split. Rescue tries fewer jumps first and checks competing mappings at that depth. For other records, it tries the ordinary bounded search first and uses the checksum combinations if that search cannot advance.

The known prefix ends at the first possible allocation boundary after the record header. The pool extends up to 64 units before that boundary and 64 units beyond the expected start of the last unit. It excludes the prefix and all previously used units. Larger records use the closest available units to the last block of the prefix.

| Units still needed, including the final partial unit | Maximum candidate units |
| --- | --- |
| 1, 2 or 3 | 128, 129 or 130 |
| 4 | 45 |
| 5 | 22 |
| 6 | 15 |
| 7 | 11 |
| 8 through 10 | 10 |

Rescue compares the CRC contributions of the two halves of each order. Each half has at most 30,240 orders, covering at most 3,628,800 complete orders per search. A match still requires disjoint source runs, jumps of at most 64 units from the preceding run’s end, and full file validation. Two accepted physical mappings are ambiguous even if they produce identical bytes.

The search stays within one selected extent. Split PNG or gzip trailers and records with more than ten trailing units fall outside this pass. Repeated data can exhaust the shared work budgets. A limited search discards unfinished reconstructions. CRCs can collide and cannot establish the original allocation order.
