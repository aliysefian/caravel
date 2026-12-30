"""The blog's Post in the Django admin, configured like the Caravel admin's list: 25 rows, newest first."""
from django.contrib import admin

from .models import Post


@admin.register(Post)
class PostAdmin(admin.ModelAdmin):
    list_display = ["id", "title", "published"]
    list_per_page = 25
    ordering = ["-id"]
    search_fields = ["title", "content"]
    show_full_result_count = False  # one COUNT per page instead of two
