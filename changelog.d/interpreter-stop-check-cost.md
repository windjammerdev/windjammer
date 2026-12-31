### Improved
- **Hot interpreted loops spend less time checking for a stop.** The check no longer reloads the flag's address on every iteration, and its way out no longer makes the loop keep running totals in memory: a loop that sums products of struct fields runs in a little over half the time.
