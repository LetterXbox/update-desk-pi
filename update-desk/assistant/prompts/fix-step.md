Item: {item}
Host: {host}
Record: {record}
Fix attempt {attempt} of {attempts}, until {until}

The desk's verification failed:
{checks}

Your calls in the step before, with their results:
{calls}

Find the cause and fix it. Change one thing at a time and check it. Then
call `ud_item_report` with outcome `fixed`, `failed` or `needs_approval`,
and a short summary. If nothing works, the desk restores the backup.
