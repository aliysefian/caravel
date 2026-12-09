from django.urls import path

from blog.rest import PostList
from blog.views import posts

urlpatterns = [path("api/posts", posts), path("api/v1/posts", PostList.as_view())]
