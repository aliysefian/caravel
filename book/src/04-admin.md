# Part 4: Using the admin

Open **Articles** and try these. Each one demonstrates a promise Caravel makes.

## The server is the judge

Click **New article**, leave **Title** empty, put anything in **Body**, and save.

The form stays open and shows *"This field may not be blank."* under the title. That
message came from the **server**, not from the browser. The browser would have let you
type more than 120 characters if you had removed its length limit — the server would still
refuse. You never have to wonder whether a rule is "only in the UI".

Now fill the form properly and save. The article appears in the table.

## Search, filter, sort

Create five or six articles, some published, some not.

* Type in **Search** — it matches titles.
* Use **Published: Yes / No** to filter.
* Click a column header to sort; click again to reverse.

Sorting and filtering are limited to the fields you marked in the model. Asking for
anything else is rejected — you cannot sort by `body` even by editing the URL.

## Two people, one article

This is the one that surprises people, so try it.

1. Open the admin in **two browser windows** (use a private window for the second) and
   sign in to both.
2. In window A, click the pencil on an article. Leave the form open.
3. In window B, edit the **same** article's title and save.
4. Back in window A, change the body and save.

Window A shows:

> *Someone else changed this article after you opened it. Your changes were not saved.*
> **[Load latest version]**

Nothing was overwritten. Click **Load latest version**: the form now shows the new title
from window B, your own edit is still to be redone, and saving works.

Behind the scenes every record carries a fingerprint (an `ETag`). The edit form sends back
the fingerprint it was opened with, and the database applies the change only if the row
still matches. Deleting works the same way.

## Delete

The bin icon asks for confirmation and names the article it is about to delete. It always
shows the *latest* version, so you cannot confirm deleting one thing and delete another.

**Next:** [add a colleague with limited access →](05-users.md)
