from django.http import JsonResponse

from .models import Post


def posts(request):
    rows = Post.objects.filter(published=True).order_by("-id").values("id", "title", "content", "published")[:25]
    return JsonResponse(list(rows), safe=False)
