Item: {item}
Host: {host}
Record: {record}
Account: {account}
Installed: {installed}
Target: {target} or newer

Update this item. The desk has backed it up.

1. Read the card below: it says how the item is installed and how it is
   updated.
2. Update it with the card's method to the target version or newer. Use
   `ud_root` for root actions{root_note}.
3. Check the result with the card's version command if you can.
4. Call `ud_item_report` with outcome `updated`, `failed` or
   `needs_approval`, and a short summary. Then stop.

The card:
{card}
