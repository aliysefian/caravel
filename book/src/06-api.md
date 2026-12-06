# Part 6: Talking to the API

The admin is only a client of a JSON API. You can use the same API from scripts. Start the
server (`caravel runserver`) and open another terminal.

## Sign in

```bash
curl -c jar -H 'Content-Type: application/json' \
  -d '{"username":"admin","password":"YOUR PASSWORD"}' \
  http://127.0.0.1:8000/admin/api/login
```

The reply contains a `csrf_token`; the session itself is in the cookie file `jar`. Keep
the token in a shell variable:

```bash
CSRF=<paste the csrf_token here>
```

Every request that changes data must send it as `X-CSRF-Token`. That is what stops other
websites from acting as you.

## Create

```bash
curl -i -b jar -H "X-CSRF-Token: $CSRF" -H 'Content-Type: application/json' \
  -d '{"title":"Hello Caravel","body":"My first article","published":true}' \
  http://127.0.0.1:8000/admin/api/models/articles/records
```

```text
HTTP/1.1 201 Created
etag: "1707140decb4f5b1426e76c530d19f8f"

{"body":"My first article","id":1,"published":true,"title":"Hello Caravel"}
```

Note the `etag`. Invalid data gets a structured answer:

```bash
curl -s -b jar -H "X-CSRF-Token: $CSRF" -H 'Content-Type: application/json' \
  -d '{"title":"","body":"x","published":true}' \
  http://127.0.0.1:8000/admin/api/models/articles/records
```

```text
{"error":{"code":"validation_error","fields":{"title":["This field may not be blank."]},"message":"The submitted data is invalid."}}
```

## Read

```bash
curl -s -b jar 'http://127.0.0.1:8000/admin/api/models/articles/records?sort=-id&filter.published=true&q=hello'
```

Parameters: `page`, `per_page` (max 100), `sort` (`field` or `-field`), `q`, and
`filter.<field>`. Unknown ones are rejected.

## Update — and why it asks for `If-Match`

Try to change the article without saying which version you are editing:

```bash
curl -s -b jar -X PATCH -H "X-CSRF-Token: $CSRF" -H 'Content-Type: application/json' \
  -d '{"published":false}' http://127.0.0.1:8000/admin/api/models/articles/records/1
```

```text
{"error":{"code":"precondition_required","message":"An If-Match header with the record's current ETag is required."}}
```

Send the `etag` you received (a wrong or outdated one gets `412 precondition_failed` and
nothing is written):

```bash
curl -s -b jar -X PATCH -H "X-CSRF-Token: $CSRF" -H 'If-Match: "1707140decb4f5b1426e76c530d19f8f"' \
  -H 'Content-Type: application/json' -d '{"published":false}' \
  http://127.0.0.1:8000/admin/api/models/articles/records/1
```

This is the same rule the browser follows, so scripts and people can never silently
overwrite each other.

Every endpoint, parameter and status code is in the
[API reference](https://github.com/aliysefian/caravel/blob/main/docs/api.md).

**Next:** [where to go next →](07-next.md)
