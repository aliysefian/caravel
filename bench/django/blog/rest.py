"""Django REST framework equivalent of caravel-rest's `GET /api/v1/posts` for the benchmark.

Same data, same JSON envelope, same bounds (page_size <= 100), anonymous callers see published posts only.
"""
from rest_framework import generics, serializers
from rest_framework.pagination import PageNumberPagination
from rest_framework.permissions import AllowAny
from rest_framework.renderers import JSONRenderer
from rest_framework.response import Response

from .models import Post


class PostSerializer(serializers.ModelSerializer):
    class Meta:
        model = Post
        fields = ["id", "title", "content", "published"]
        read_only_fields = ["id", "published"]


class Pagination(PageNumberPagination):
    page_size = 25
    page_size_query_param = "page_size"
    max_page_size = 100

    def get_paginated_response(self, data):
        p = self.page
        return Response(
            {
                "count": p.paginator.count,
                "page": p.number,
                "page_size": self.get_page_size(self.request),
                "total_pages": p.paginator.num_pages,
                "next": p.next_page_number() if p.has_next() else None,
                "previous": p.previous_page_number() if p.has_previous() else None,
                "results": data,
            }
        )


class PostList(generics.ListAPIView):
    queryset = Post.objects.filter(published=True).order_by("-id")
    serializer_class = PostSerializer
    pagination_class = Pagination
    permission_classes = [AllowAny]
    renderer_classes = [JSONRenderer]
