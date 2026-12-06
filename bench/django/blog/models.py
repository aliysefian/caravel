from django.db import models


class Post(models.Model):
    title = models.CharField(max_length=200)
    content = models.TextField()
    published = models.BooleanField(default=False)

    class Meta:
        managed = False  # schema is created by the Rust migration, shared by all targets
        db_table = "blog_posts"
