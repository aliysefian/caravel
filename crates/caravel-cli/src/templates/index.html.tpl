<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{{ title }}</title>
<link rel="stylesheet" href="{{ static("site.css") }}">
</head>
<body>
<main>
<h1>{{ title }}</h1>
<p>{% if notes == 1 %}There is 1 note.{% else %}There are {{ notes }} notes.{% endif %}</p>
<p>{% if caller %}Signed in as {{ caller.username }}. {% endif %}<a href="/admin/">Admin</a></p>
</main>
</body>
</html>
